import { createHash } from "node:crypto";
import { readdir, readFile, stat } from "node:fs/promises";
import path from "node:path";

import { getFailedReplacementSave } from "../../../src/nodeGraph/failedReplacementSave";
import { getResultTaint, isPartialSaveRefusal } from "../../../src/nodeGraph/partialFlowTaint";
import { parseDbTable, parseLocTable, readDbTablePreamble, readPackIndex, readPayload } from "../../../src/packCore";
import { DBNameToDBVersions } from "../../../src/schema";
import type { FlowParityRoots } from "./env";
import type { FlowNodeResult, FlowOutputFile, FlowOutputPack, FlowRunResult } from "./types";

const MAX_ROWS_PER_TABLE = 200;
const MAX_TEXT_BYTES = 4096;

export const sha256Hex = (data: Uint8Array | string): string => createHash("sha256").update(data).digest("hex");

const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Replaces the temp folders with `<GAME>` and `<TMP>`, whatever the slash style or letter case. */
export const createPathNormalizer = (
  roots: Pick<FlowParityRoots, "gamePath" | "root">,
  /** More folders to label, most specific first (the real-corpus run labels the real game and Workshop folders). */
  extraLabels: ReadonlyArray<readonly [string, string]> = [],
) => {
  const replacements: Array<[RegExp, string]> = [];
  for (const [folder, label] of [[roots.gamePath, "<GAME>"], [roots.root, "<TMP>"], ...extraLabels] as const) {
    for (const variant of [folder, folder.replace(/\\/g, "/"), folder.replace(/\\/g, "\\\\")]) {
      replacements.push([new RegExp(escapeRegExp(variant), "gi"), label]);
    }
  }
  const normalizeText = (value: string): string =>
    replacements.reduce((text, [pattern, label]) => text.replace(pattern, label), value);
  const normalizeJson = <T>(value: T): T =>
    value === undefined ? value : (JSON.parse(normalizeText(JSON.stringify(value))) as T);
  return { normalizeText, normalizeJson };
};
export type PathNormalizer = ReturnType<typeof createPathNormalizer>;

/** Every file under `directory`: relative path (forward slashes), size and SHA-256. */
export const snapshotFolder = async (directory: string): Promise<Map<string, { size: number; sha256: string }>> => {
  const snapshot = new Map<string, { size: number; sha256: string }>();
  const walk = async (current: string) => {
    for (const entry of (await readdir(current, { withFileTypes: true })).sort((a, b) => (a.name < b.name ? -1 : 1))) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) await walk(full);
      else if (entry.isFile()) {
        const buffer = await readFile(full);
        snapshot.set(path.relative(directory, full).replace(/\\/g, "/"), {
          size: buffer.length,
          sha256: sha256Hex(buffer),
        });
      }
    }
  };
  await walk(directory);
  return snapshot;
};

const cellValue = (
  cell: { fields: Array<{ type: string; val: unknown }>; fieldIndex: number },
  fieldType: string,
): unknown => {
  const render = (value: unknown): unknown =>
    typeof value === "bigint" ? value.toString() : Buffer.isBuffer(value) ? value.toString("hex") : value;
  const useLast = /^(StringU8|StringU16|OptionalStringU8|OptionalStringU16)$/.test(fieldType);
  const field = useLast ? cell.fields[cell.fields.length - 1] : cell.fields[0];
  return cell.fields.length === 0 ? null : render(field.val);
};

const describePack = async (packPath: string, digestOnly = false): Promise<FlowOutputPack> => {
  let pack;
  try {
    pack = readPackIndex(packPath, { game: "wh3" });
  } catch (error) {
    return { entries: [], error: error instanceof Error ? error.message : String(error) };
  }
  const entries: FlowOutputPack["entries"] = [];
  for (const entry of pack.entries) {
    const payload = await readPayload(pack, entry);
    const described: FlowOutputPack["entries"][number] = {
      name: entry.name,
      size: payload.length,
      sha256: sha256Hex(payload),
    };
    try {
      let table;
      if (/\.loc$/i.test(entry.name)) {
        table = parseLocTable(payload);
      } else if (/^db\\([^\\]+)\\/i.test(entry.name)) {
        const tableName = /^db\\([^\\]+)\\/i.exec(entry.name)![1];
        const preamble = readDbTablePreamble(payload);
        const versions = DBNameToDBVersions.wh3[tableName] ?? [];
        const schema = versions.find((candidate) => candidate.version === (preamble.version ?? 0));
        if (!schema) throw new Error(`no schema version ${preamble.version ?? 0} for ${tableName}`);
        table = parseDbTable(payload, schema);
      }
      if (!table && !digestOnly && payload.length <= 2048) described.text = payload.toString("utf8");
      if (table) {
        const rows = (digestOnly ? table.rows : table.rows.slice(0, MAX_ROWS_PER_TABLE)).map((row) =>
          row.cells.map((cell) => cellValue(cell as any, table.schema.fields[cell.fieldIndex].field_type)),
        );
        if (digestOnly) {
          // Real mod data never goes into a golden: only how many rows and a digest of their decoded values.
          described.rowCount = rows.length;
          described.rowsSha256 = sha256Hex(JSON.stringify(rows));
        } else {
          described.rows = rows;
        }
      }
    } catch (error) {
      described.decodeError = error instanceof Error ? error.message : String(error);
    }
    entries.push(described);
  }
  return { entries };
};

/** Files added, changed or removed under `<GAME>` between the two snapshots, with decoded packs. */
export const describeOutputFiles = async (
  roots: FlowParityRoots,
  before: Map<string, { size: number; sha256: string }>,
  after: Map<string, { size: number; sha256: string }>,
  normalizer: PathNormalizer,
  digestOnly = false,
): Promise<FlowOutputFile[]> => {
  const files: FlowOutputFile[] = [];
  for (const relative of [...new Set([...before.keys(), ...after.keys()])].sort()) {
    const was = before.get(relative);
    const now = after.get(relative);
    if (was && now && was.sha256 === now.sha256) continue;
    if (!now) {
      files.push({ path: relative, change: "removed" });
      continue;
    }
    const file: FlowOutputFile = {
      path: relative,
      change: was ? "changed" : "added",
      size: now.size,
      sha256: now.sha256,
    };
    const full = path.join(roots.root, ...relative.split("/"));
    if (/\.pack(\.withheld\d*)?$/i.test(relative)) {
      file.pack = normalizer.normalizeJson(await describePack(full, digestOnly));
    } else if (!digestOnly && (await stat(full)).size <= MAX_TEXT_BYTES) {
      file.text = normalizer.normalizeText((await readFile(full)).toString("utf8"));
    }
    files.push(file);
  }
  return files;
};

/** The slim, comparable form of what `executeNodeGraph` returned (accepted difference D-SLIM). */
export const normalizeTsRunResult = (
  raw: {
    success: boolean;
    error?: string;
    executionResults: Map<string, any>;
    totalExecuted: number;
    successCount: number;
    failureCount: number;
    skippedNodeIds?: string[];
  },
  normalizer: PathNormalizer,
): FlowRunResult => {
  const nodes: Record<string, FlowNodeResult> = {};
  for (const id of [...raw.executionResults.keys()].sort()) {
    const result = raw.executionResults.get(id);
    const node: FlowNodeResult = { success: result.success === true };
    if (result.error !== undefined) node.error = normalizer.normalizeText(String(result.error));
    if (result.warnings?.length)
      node.warnings = result.warnings.map((warning: string) => normalizer.normalizeText(warning));
    node.taint = normalizer.normalizeJson(getResultTaint(result));
    if (isPartialSaveRefusal(result)) node.partialSaveRefusal = true;
    const failedReplacement = getFailedReplacementSave(result);
    if (failedReplacement) node.failedReplacementSave = normalizer.normalizeJson(failedReplacement);
    nodes[id] = node;
  }
  const run: FlowRunResult = {
    success: raw.success,
    totalExecuted: raw.totalExecuted,
    successCount: raw.successCount,
    failureCount: raw.failureCount,
    skippedNodeIds: [...(raw.skippedNodeIds ?? [])].sort(),
    executionOrder: [...raw.executionResults.keys()],
    nodes,
  };
  if (raw.error !== undefined) run.error = normalizer.normalizeText(raw.error);
  return run;
};
