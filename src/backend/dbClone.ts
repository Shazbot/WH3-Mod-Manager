// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for
// `executeDBDuplication` and the reference tree builders: building the `db_clone_execute`, `db_clone_tree` and
// `db_clone_indirect_refs` arguments, turning `db_clone_progress` events into the dialog's progress updates, and
// rebuilding the memory destination's `PackedFile[]` and the nested tree from the command results. Kept free of
// Electron so they can be unit tested.
import type { AmendedSchemaField, DBVersion, PackedFile } from "../packFileTypes";
import { LocFields, LocVersion } from "../packFileTypes";
import type {
  VanillaPackIndexArg,
  DbCloneExecuteArgs,
  DbCloneExecuteResult,
  DbCloneGeneratedFile,
  DbCloneProgress,
  DbCloneCellRef,
  DbCloneIndirectRefsArgs,
  DbCloneSelectedNode,
  DbCloneTreeArgs,
  DbCloneTreeNode,
  DbCloneTreeWireNode,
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
  /** Required: null only when no index can exist; identity + null path when it is not confirmed. */
  vanillaPackIndex: VanillaPackIndexArg | null;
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
    vanillaPackIndex: inputs.vanillaPackIndex,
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

// -- Reference trees (`db_clone_tree`, `db_clone_indirect_refs`) -------------------------------------------------

/**
 * The `DBCell` / node cell as the wire wants it: a missing string would vanish from the JSON and fail the call, so it
 * is "". The only renderer caller (`DBDuplication`) passes complete cells, so this only matters for a malformed call.
 * An empty table or column name matches nothing in a schema, as `undefined` did; an empty value can match an empty
 * cell where the old code's `undefined` could not (the old root lookup already read a missing value as "").
 */
const cellRef = (
  tableName: string | undefined,
  columnName: string | undefined,
  value: string | undefined,
): DbCloneCellRef => ({
  tableName: tableName ?? "",
  columnName: columnName ?? "",
  value: value ?? "",
});

export const dbCellRefs = (cells: DBCell[]): DbCloneCellRef[] =>
  cells.map(([tableName, columnName, value]) => cellRef(tableName, columnName, value));

const nodeCellRef = (node: Pick<IViewerTreeNodeWithData, "tableName" | "columnName" | "value">) =>
  cellRef(node.tableName, node.columnName, node.value);

/**
 * `existingTree` as the command's flat pre-order list (a parent before its children, siblings in order), or an empty
 * list when there is none. Iterative: the tree can be thousands of levels deep. Missing strings become "" (the
 * TypeScript compared a missing table name with nothing), and `isIndirectRef` is kept only where it was set.
 */
export const flattenExistingDBCloneTree = (tree: IViewerTreeNodeWithData | undefined | null): DbCloneTreeWireNode[] => {
  if (!tree) return [];
  const list: DbCloneTreeWireNode[] = [];
  const stack: Array<{ node: IViewerTreeNodeWithData; parent: number | null }> = [{ node: tree, parent: null }];
  while (stack.length > 0) {
    const { node, parent } = stack.pop()!;
    const index = list.length;
    const entry: DbCloneTreeWireNode = {
      name: node.name ?? "",
      tableName: node.tableName ?? "",
      columnName: node.columnName ?? "",
      value: node.value ?? "",
      parent,
    };
    if (node.isIndirectRef !== undefined) entry.isIndirectRef = node.isIndirectRef;
    list.push(entry);
    const children = (node.children ?? []) as IViewerTreeNodeWithData[];
    for (let i = children.length - 1; i >= 0; i--) stack.push({ node: children[i], parent: index });
  }
  return list;
};

/** What `buildDBReferenceTree` is called with, plus the paths and the game, read once by the caller. */
export interface DbCloneTreeInputs {
  packPath: string;
  game: string;
  schemaPath: string;
  dataFolder: string | null;
  dbPackName: string;
  vanillaPackIndex: VanillaPackIndexArg | null;
  dbName: string;
  dbSubname?: string | null;
  deepCloneTarget: { row: number; col: number };
  existingRefs: DBCell[];
  selectedNodesByName: IViewerTreeNodeWithData[];
  /** `flattenExistingDBCloneTree(existingTree)`. */
  existingTree: DbCloneTreeWireNode[];
}

export const buildDbCloneTreeArgs = (inputs: DbCloneTreeInputs): DbCloneTreeArgs => ({
  packPath: inputs.packPath,
  game: inputs.game,
  schemaPath: inputs.schemaPath,
  dataFolder: inputs.dataFolder,
  dbPackName: inputs.dbPackName,
  vanillaPackIndex: inputs.vanillaPackIndex,
  dbName: inputs.dbName,
  // The TypeScript passed `dbSubname ?? ""`: a missing subname selects the first physical file.
  dbSubname: inputs.dbSubname ?? "",
  row: inputs.deepCloneTarget.row,
  col: inputs.deepCloneTarget.col,
  existingRefs: dbCellRefs(inputs.existingRefs),
  selectedNodes: inputs.selectedNodesByName.map(nodeCellRef),
  existingTree: inputs.existingTree,
});

export interface DbCloneIndirectInputs {
  packPath: string;
  game: string;
  schemaPath: string;
  dataFolder: string | null;
  dbPackName: string;
  vanillaPackIndex: VanillaPackIndexArg | null;
  selectedNode: IViewerTreeNodeWithData;
  existingRefs: DBCell[];
}

export const buildDbCloneIndirectArgs = (inputs: DbCloneIndirectInputs): DbCloneIndirectRefsArgs => ({
  packPath: inputs.packPath,
  game: inputs.game,
  schemaPath: inputs.schemaPath,
  dataFolder: inputs.dataFolder,
  dbPackName: inputs.dbPackName,
  vanillaPackIndex: inputs.vanillaPackIndex,
  selectedNode: nodeCellRef(inputs.selectedNode),
  existingRefs: dbCellRefs(inputs.existingRefs),
});

/** A node as the TypeScript builders made it; `isIndirectRef` is absent unless the command set it (true or false). */
const treeNode = (wire: DbCloneTreeWireNode): IViewerTreeNodeWithData => {
  const node = {
    name: wire.name,
    children: [],
    tableName: wire.tableName,
    columnName: wire.columnName,
    value: wire.value,
  } as unknown as IViewerTreeNodeWithData;
  if (wire.isIndirectRef != null) node.isIndirectRef = wire.isIndirectRef;
  return node;
};

/** The nested tree of a `db_clone_tree` result: entry 0 is the wrapper, children keep the list order. */
export const rebuildDBCloneTree = (list: DbCloneTreeWireNode[]): IViewerTreeNodeWithData => {
  const nodes = list.map(treeNode);
  list.forEach((wire, index) => {
    if (wire.parent == null) return;
    if (wire.parent >= index) throw new Error(`Invalid DB clone tree: entry ${index} has parent ${wire.parent}`);
    nodes[wire.parent].children.push(nodes[index]);
  });
  return nodes[0];
};

/** The nodes of a `db_clone_indirect_refs` result: parentless, in order. */
export const rebuildDBCloneIndirectNodes = (list: DbCloneTreeWireNode[]): IViewerTreeNodeWithData[] =>
  list.map(treeNode);
