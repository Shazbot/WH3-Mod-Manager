// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for
// `executeDBDuplication`: building the `db_clone_execute` arguments, turning `db_clone_progress` events into the
// dialog's progress updates, and rebuilding the memory destination's `PackedFile[]` from the command result. Kept
// free of Electron so they can be unit tested.
import type { AmendedSchemaField, DBVersion, PackedFile } from "../packFileTypes";
import { LocFields, LocVersion } from "../packFileTypes";
import type {
  DbCloneExecuteArgs,
  DbCloneExecuteResult,
  DbCloneGeneratedFile,
  DbCloneProgress,
  DbCloneSelectedNode,
  DbCloneTreeNode,
} from "./bindings";

export const DB_CLONE_PROGRESS_EVENT = "db_clone_progress";

const hasOwn = (record: object, key: string) => Object.prototype.hasOwnProperty.call(record, key);

/** The node fields as the wire types want them: strings, and a boolean for the optional `isIndirectRef`. */
const wireNode = (node: Partial<IViewerTreeNodeWithData>) => ({
  name: node.name ?? "",
  tableName: node.tableName ?? "",
  columnName: node.columnName ?? "",
  value: node.value ?? "",
  isIndirectRef: !!node.isIndirectRef,
});

/**
 * The tree as a flat pre-order list (a parent before its children, siblings in order), without recursion: the tree
 * can be thousands of levels deep.
 */
export const flattenDBCloneTree = (treeData: IViewerTreeNodeWithData): DbCloneTreeNode[] => {
  const tree: DbCloneTreeNode[] = [];
  const stack: Array<{ node: IViewerTreeNodeWithData; parent: number | null }> = [{ node: treeData, parent: null }];
  while (stack.length > 0) {
    const { node, parent } = stack.pop()!;
    const index = tree.length;
    tree.push({ ...wireNode(node), parent });
    const children = (node.children ?? []) as IViewerTreeNodeWithData[];
    for (let i = children.length - 1; i >= 0; i--) stack.push({ node: children[i], parent: index });
  }
  return tree;
};

/** `[name, value]` pairs of a rename record. A null or undefined value is absent for the clone; "" is kept. */
export const renamePairs = (record: Record<string, string> | undefined | null): [string, string][] => {
  const pairs: [string, string][] = [];
  if (!record) return pairs;
  for (const name of Object.keys(record)) {
    const value = record[name];
    if (value == null) continue;
    pairs.push([name, value]);
  }
  return pairs;
};

export interface DbCloneExecuteInputs {
  packPath: string;
  game: string;
  schemaPath: string;
  dataFolder: string | null;
  dbPackName: string;
  vanillaPackIndexPath?: string | null;
  vanillaLocCachePath?: string | null;
  nodesNamesToDuplicate: string[];
  nodeNameToRef: Record<string, IViewerTreeNodeWithData>;
  nodeNameToRenameValue: Record<string, string>;
  defaultNodeNameToRenameValue: Record<string, string>;
  treeData: IViewerTreeNodeWithData;
  saveOptions: DBCloneSaveOptions;
  /** `ddMMyy_HHmmss`. */
  timestamp: string;
}

/**
 * The arguments of `db_clone_execute`. Names are looked up as own properties only: a node called `constructor` or
 * `toString` is not found by accident (the old code read the prototype's member and then failed on it).
 */
export const buildDbCloneExecuteArgs = (inputs: DbCloneExecuteInputs): DbCloneExecuteArgs => {
  const selectedNodes: DbCloneSelectedNode[] = [];
  for (const lookupName of inputs.nodesNamesToDuplicate) {
    if (!hasOwn(inputs.nodeNameToRef, lookupName)) continue;
    const node = inputs.nodeNameToRef[lookupName];
    if (!node) continue;
    selectedNodes.push({ lookupName, ...wireNode(node) });
  }
  return {
    packPath: inputs.packPath,
    game: inputs.game,
    schemaPath: inputs.schemaPath,
    dataFolder: inputs.dataFolder,
    dbPackName: inputs.dbPackName,
    vanillaPackIndexPath: inputs.vanillaPackIndexPath ?? null,
    vanillaLocCachePath: inputs.vanillaLocCachePath ?? null,
    selectedNames: [...inputs.nodesNamesToDuplicate],
    selectedNodes,
    tree: flattenDBCloneTree(inputs.treeData),
    renameValues: renamePairs(inputs.nodeNameToRenameValue),
    defaultRenameValues: renamePairs(inputs.defaultNodeNameToRenameValue),
    isAppendSave: inputs.saveOptions.isAppendSave,
    savePackedFileName: inputs.saveOptions.savePackedFileName,
    savePackFileName: inputs.saveOptions.savePackFileName,
    destination: inputs.saveOptions.destination,
    timestamp: inputs.timestamp,
  };
};

/**
 * A backend event listener for one `db_clone_execute` request: events of other requests and other names are
 * ignored; the rest are forwarded as `DBDuplicationProgress` without throttling.
 */
export const createDbCloneProgressListener = (requestId: string, send: (progress: DBDuplicationProgress) => void) => {
  return (eventName: string, payloadJson: string) => {
    if (eventName !== DB_CLONE_PROGRESS_EVENT) return;
    let event: DbCloneProgress;
    try {
      event = JSON.parse(payloadJson) as DbCloneProgress;
    } catch {
      return;
    }
    if (event.requestId !== requestId) return;
    send({
      stage: event.stage as DBDuplicationStage,
      message: event.message ?? undefined,
      current: event.current ?? undefined,
      total: event.total ?? undefined,
    });
  };
};

/** The terminal progress update of a finished command, or nothing when the result has no message. */
export const terminalDbCloneProgress = (result: DbCloneExecuteResult): DBDuplicationProgress | undefined =>
  result.message == null ? undefined : { stage: result.status, message: result.message };

const generatedDbFile = (file: DbCloneGeneratedFile): PackedFile => {
  const tableSchema = JSON.parse(file.tableSchema ?? "null") as DBVersion;
  const schemaFields = file.cells.map(
    (cell): AmendedSchemaField => ({
      name: cell.name,
      type: "Buffer",
      fields: [{ type: "Buffer", val: Buffer.from(cell.bytesBase64, "base64") }],
      resolvedKeyValue: cell.value,
    }),
  );
  return {
    name: file.name,
    schemaFields,
    version: file.version ?? undefined,
    tableSchema,
    file_size: file.fileSize,
    start_pos: -1,
  } as PackedFile;
};

const generatedLocFile = (file: DbCloneGeneratedFile): PackedFile => {
  const schemaFields = file.cells.map((cell, index): AmendedSchemaField => {
    const field = LocFields[index % LocFields.length];
    return {
      name: field.name,
      resolvedKeyValue: cell.value,
      type: "Buffer",
      fields: [{ type: "Buffer", val: Buffer.from(cell.bytesBase64, "base64") }],
      isKey: field.is_key,
    };
  });
  return {
    name: file.name,
    schemaFields,
    file_size: file.fileSize,
    version: file.version ?? undefined,
    tableSchema: LocVersion,
    start_pos: -1,
  } as PackedFile;
};

/** The memory destination's `generatedPackedFiles`, as `executeDBDuplication` built them before the Rust command. */
export const rebuildGeneratedPackedFiles = (files: DbCloneGeneratedFile[]): PackedFile[] =>
  files.map((file) => (file.kind === "loc" ? generatedLocFile(file) : generatedDbFile(file)));
