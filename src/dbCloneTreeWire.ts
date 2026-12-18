/** Renderer safe helpers for the DB Clone tree wire format. */
import type { AmendedSchemaField, DBVersion, PackedFile } from "./packFileTypes";
import { LocFields, LocVersion } from "./packFileTypes";
import type {
  DbCloneCellRef,
  DbCloneExecuteArgs,
  DbCloneGeneratedFile,
  DbCloneIndirectRefsArgs,
  DbCloneSelectedNode,
  DbCloneTreeArgs,
  DbCloneTreeNode,
  DbCloneTreeWireNode,
  VanillaPackIndexArg,
} from "./backend/bindings";

const cellRef = (tableName?: string, columnName?: string, value?: string): DbCloneCellRef => ({
  tableName: tableName ?? "",
  columnName: columnName ?? "",
  value: value ?? "",
});

const nodeCellRef = (node: Pick<IViewerTreeNodeWithData, "tableName" | "columnName" | "value">) =>
  cellRef(node.tableName, node.columnName, node.value);
const wireNode = (node: Partial<IViewerTreeNodeWithData>) => ({
  name: node.name ?? "",
  tableName: node.tableName ?? "",
  columnName: node.columnName ?? "",
  value: node.value ?? "",
  isIndirectRef: !!node.isIndirectRef,
});

export const flattenExistingDBCloneTree = (tree: IViewerTreeNodeWithData | undefined | null): DbCloneTreeWireNode[] => {
  if (!tree) return [];
  const list: DbCloneTreeWireNode[] = [];
  const stack: Array<{ node: IViewerTreeNodeWithData; parent: number | null }> = [{ node: tree, parent: null }];
  while (stack.length) {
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

export const buildDbCloneTreeArgs = (input: {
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
  existingTree: DbCloneTreeWireNode[];
}): DbCloneTreeArgs => ({
  packPath: input.packPath,
  game: input.game,
  schemaPath: input.schemaPath,
  dataFolder: input.dataFolder,
  dbPackName: input.dbPackName,
  vanillaPackIndex: input.vanillaPackIndex,
  dbName: input.dbName,
  dbSubname: input.dbSubname ?? "",
  row: input.deepCloneTarget.row,
  col: input.deepCloneTarget.col,
  existingRefs: input.existingRefs.map(([table, column, value]) => cellRef(table, column, value)),
  selectedNodes: input.selectedNodesByName.map(nodeCellRef),
  existingTree: input.existingTree,
});

export const buildDbCloneIndirectArgs = (input: {
  packPath: string;
  game: string;
  schemaPath: string;
  dataFolder: string | null;
  dbPackName: string;
  vanillaPackIndex: VanillaPackIndexArg | null;
  selectedNode: IViewerTreeNodeWithData;
  existingRefs: DBCell[];
}) => ({
  packPath: input.packPath,
  game: input.game,
  schemaPath: input.schemaPath,
  dataFolder: input.dataFolder,
  dbPackName: input.dbPackName,
  vanillaPackIndex: input.vanillaPackIndex,
  selectedNode: nodeCellRef(input.selectedNode),
  existingRefs: input.existingRefs.map(([table, column, value]) => cellRef(table, column, value)),
});

export const buildDbCloneExecuteArgs = (input: {
  packPath: string;
  game: string;
  schemaPath: string;
  dataFolder: string | null;
  dbPackName: string;
  vanillaPackIndex: VanillaPackIndexArg | null;
  nodesNamesToDuplicate: string[];
  nodeNameToRef: Record<string, IViewerTreeNodeWithData>;
  nodeNameToRenameValue: Record<string, string>;
  defaultNodeNameToRenameValue: Record<string, string>;
  treeData: IViewerTreeNodeWithData;
  saveOptions: DBCloneSaveOptions;
  timestamp: string;
}): DbCloneExecuteArgs => {
  const tree: DbCloneTreeNode[] = [];
  const stack: Array<{ node: IViewerTreeNodeWithData; parent: number | null }> = [
    { node: input.treeData, parent: null },
  ];
  while (stack.length) {
    const { node, parent } = stack.pop()!;
    const index = tree.length;
    tree.push({ ...wireNode(node), parent });
    const children = (node.children ?? []) as IViewerTreeNodeWithData[];
    for (let i = children.length - 1; i >= 0; i--) stack.push({ node: children[i], parent: index });
  }
  const selectedNodes: DbCloneSelectedNode[] = [];
  for (const lookupName of input.nodesNamesToDuplicate) {
    if (!Object.prototype.hasOwnProperty.call(input.nodeNameToRef, lookupName)) continue;
    const node = input.nodeNameToRef[lookupName];
    if (node) selectedNodes.push({ lookupName, ...wireNode(node) });
  }
  const pairs = (record: Record<string, string>) =>
    Object.keys(record)
      .filter((key) => record[key] != null)
      .map((key) => [key, record[key]] as [string, string]);
  return {
    packPath: input.packPath,
    game: input.game,
    schemaPath: input.schemaPath,
    dataFolder: input.dataFolder,
    dbPackName: input.dbPackName,
    vanillaPackIndex: input.vanillaPackIndex,
    vanillaLocCachePath: null,
    selectedNames: [...input.nodesNamesToDuplicate],
    selectedNodes,
    tree,
    renameValues: pairs(input.nodeNameToRenameValue),
    defaultRenameValues: pairs(input.defaultNodeNameToRenameValue),
    isAppendSave: input.saveOptions.isAppendSave,
    savePackedFileName: input.saveOptions.savePackedFileName,
    savePackFileName: input.saveOptions.savePackFileName,
    destination: input.saveOptions.destination,
    timestamp: input.timestamp,
  };
};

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

export const rebuildDBCloneTree = (list: DbCloneTreeWireNode[]): IViewerTreeNodeWithData => {
  const nodes = list.map(treeNode);
  list.forEach((wire, index) => {
    if (wire.parent == null) return;
    if (wire.parent >= index) throw new Error(`Invalid DB clone tree: entry ${index} has parent ${wire.parent}`);
    nodes[wire.parent].children.push(nodes[index]);
  });
  return nodes[0];
};

export const rebuildDBCloneIndirectNodes = (list: DbCloneTreeWireNode[]): IViewerTreeNodeWithData[] =>
  list.map(treeNode);

const packedGeneratedFile = (file: DbCloneGeneratedFile): PackedFile => {
  const cells =
    file.kind === "loc"
      ? file.cells.map((cell, index) => ({
          name: LocFields[index % LocFields.length].name,
          value: cell.value,
          isKey: LocFields[index % LocFields.length].is_key,
          bytesBase64: cell.bytesBase64,
        }))
      : file.cells.map((cell) => ({ ...cell, isKey: undefined }));
  const schemaFields = cells.map((cell): AmendedSchemaField => ({
    name: cell.name,
    type: "Buffer",
    // The Electron main process builds a Buffer, which reaches the renderer as a Uint8Array; build that directly.
    fields: [
      {
        type: "Buffer",
        val: Uint8Array.from(atob(cell.bytesBase64), (byte) => byte.charCodeAt(0)) as unknown as Buffer,
      },
    ],
    resolvedKeyValue: cell.value,
    ...(cell.isKey === undefined ? {} : { isKey: cell.isKey }),
  }));
  return {
    name: file.name,
    schemaFields,
    version: file.version ?? undefined,
    tableSchema: file.kind === "loc" ? LocVersion : (JSON.parse(file.tableSchema ?? "null") as DBVersion),
    file_size: file.fileSize,
    start_pos: -1,
  } as PackedFile;
};

export const rebuildDbCloneGeneratedFiles = (files: DbCloneGeneratedFile[]): PackedFile[] =>
  files.map(packedGeneratedFile);
