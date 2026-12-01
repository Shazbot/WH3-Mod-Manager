import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Handle, Position, useUpdateNodeInternals } from "@xyflow/react";

import { Modal } from "../../flowbite";
import { OnnxBindingSelect } from "./OnnxBindingSelect";
import { useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { SCHEMA_FIELD_TYPE } from "../../packFileTypes";
import { SupportedGames } from "../../supportedGames";
import { getTableVersion } from "../connectionRules";
import {
  createRootTreeNode,
  expandRangeAxis,
  expandTreeNode,
  findTemplatesMissingVariant,
  getSelectedCloneTables,
} from "../deepCloneTree";
import { validateLookupSchemaReference } from "../lookupSchemaValidation";
import { isSingleXmlElementTemplate, isValidXmlNameTemplate } from "../editXmlFileValidation";
import {
  dispatchNodeDataUpdate,
  nodeEditorDebugLog,
  useNodeEditorPanel,
  stopWheelPropagation,
  useDefaultTableVersions,
  useFlowOptions,
  useFlowSourcePack,
} from "./shared";
import { splitMultilineOptionValue } from "../types";
import { nativePatchColumnsToSchema } from "../nativePatchSchema";
import { getFilterRegexError, getLastFilterMatchMode, normalizeFilterMatchMode } from "../types";
import type { FilterMatchMode, FilterRow } from "../types";
import type {
  AddColumnTransformation,
  AddNewColumnNodeData,
  AggregateNestedNodeData,
  AllEnabledModsNodeData,
  AppendTextNodeData,
  ColumnSelectionDropdownNodeData,
  ColumnSelectionNodeData,
  ColumnTransformation,
  CombineSameTablesNodeData,
  CustomRowsInputNodeData,
  ConditionalBranchNodeData,
  CustomSchemaNodeData,
  EditLocTextNodeData,
  EditTextFileNodeData,
  EditXmlFileNodeData,
  LocTextRule,
  PackFileOperationRuleData,
  PackFileOperationsNodeData,
  TextFileEditRuleData,
  RemoveTablesNodeData,
  DeduplicateNodeData,
  DeepCloneNodeData,
  DeepCloneOverride,
  DeepCloneTreeNode,
  DeepCloneVariantAxis,
  DumpToTSVNodeData,
  ExtractTableNodeData,
  FilterNodeData,
  FlattenNestedNodeData,
  GenerateRowsNodeData,
  GetCounterColumnNodeData,
  GroupByAggregation,
  GroupByColumnsNodeData,
  GroupByNodeData,
  GroupedColumnsToTextNodeData,
  IndexTableNodeData,
  LookupNodeData,
  MathCeilNodeData,
  MathMaxNodeData,
  MultiFilterNodeData,
  NativePatchFlowNodeData,
  OnnxFlowNodeData,
  MultiFilterSplitValue,
  MergeChangesNodeData,
  NumericAdjustmentNodeData,
  OutputTableConfig,
  PackFilesDropdownNodeData,
  PackFilesNodeData,
  RemovePackSourceNodeData,
  ReadTSVFromPackNodeData,
  ReferenceTableLookupNodeData,
  ReverseReferenceLookupNodeData,
  SaveChangesNodeData,
  TableSelectionDropdownNodeData,
  TableSelectionNodeData,
  TextJoinNodeData,
  TextSurroundNodeData,
  XmlAttributeEdit,
  XmlAttributeEditOperation,
  XmlLocatorAttribute,
  XmlLocatorStep,
} from "./types";
import { targetHasPathButMatchesName } from "./types";
import type { OnnxInputBinding } from "../onnxFlow";

const collator = new Intl.Collator("en");

const FILTER_MATCH_MODES: FilterMatchMode[] = ["full", "partial", "regex"];

export const PackFilesDropdownNode: React.FC<{ data: PackFilesDropdownNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const currentGame = useAppSelector((state) => state.app.currentGame);

  // Get base game pack name
  const baseGamePackNames: Record<SupportedGames, string> = {
    wh2: "data.pack",
    wh3: "db.pack",
    threeKingdoms: "database.pack",
    attila: "data.pack",
    troy: "data.pack",
    pharaoh: "data.pack",
    dynasties: "data_db.pack",
    rome2: "data_rome2.pack",
    shogun2: "data.exe",
    thrones: "data.pack",
  };
  const baseGamePack = baseGamePackNames[currentGame];

  const modsFromState = useAppSelector((state) => state.app.currentPreset.mods);

  // Add base game pack if not already in the list
  const modsWithBaseGame = modsFromState.some((mod) => mod.name === baseGamePack)
    ? modsFromState.slice()
    : [{ name: baseGamePack, humanName: baseGamePack, path: "" }, ...modsFromState];

  const allMods = modsWithBaseGame.sort((firstMod, secondMod) => {
    // Keep base game pack first
    if (firstMod.name === baseGamePack) return -1;
    if (secondMod.name === baseGamePack) return 1;

    // Sort rest alphabetically by display name
    const firstName = firstMod.humanName || firstMod.name;
    const secondName = secondMod.humanName || secondMod.name;
    return collator.compare(firstName, secondName);
  });

  const [selectedPack, setSelectedPack] = useState(data.selectedPack || "");
  const [useCurrentPack, setUseCurrentPack] = useState(data.useCurrentPack || false);
  const [includeBaseGame, setIncludeBaseGame] = useState(data.includeBaseGame ?? false);

  useEffect(() => {
    setIncludeBaseGame(data.includeBaseGame ?? false);
  }, [data.includeBaseGame]);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedPack(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedPack: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleCheckboxChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setUseCurrentPack(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, useCurrentPack: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-cyan-500 rounded-lg p-4 min-w-[200px]">
      {/* No input handle: this node reads a pack by name, so nothing upstream feeds it. */}
      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <select
        value={selectedPack}
        onChange={handleDropdownChange}
        className="w-full max-w-md p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-cyan-400"
      >
        <option value="">{localized.nodeEditorSelectPack || "Select a pack..."}</option>
        {allMods.map((mod) => (
          <option key={mod.name} value={mod.name}>
            {mod.humanName || mod.name}
          </option>
        ))}
      </select>

      <div className="mt-2">
        <label className="flex items-center gap-2 cursor-pointer">
          <input type="checkbox" checked={useCurrentPack} onChange={handleCheckboxChange} className="w-4 h-4" />
          <span className="text-xs text-gray-300">
            {localized.nodeEditorWhenInsidePackUseThatPack || "When inside pack use that pack"}
          </span>
        </label>
      </div>

      <div className="mt-2">
        <label className="flex items-center gap-2 cursor-pointer">
          <input
            type="checkbox"
            checked={includeBaseGame}
            onChange={(event) => {
              const newValue = event.target.checked;
              setIncludeBaseGame(newValue);
              dispatchNodeDataUpdate(data, { nodeId: id, includeBaseGame: newValue });
            }}
            className="w-4 h-4"
          />
          <span className="text-xs text-gray-300">
            {localized.nodeEditorIncludeBaseGameData || "Include base game data"}
          </span>
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} PackFiles</div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-green-500" data-output-type="PackFiles" />
    </div>
  );
};

export const RemovePackSourceNode: React.FC<{ data: RemovePackSourceNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const baseGamePackNames: Record<SupportedGames, string> = {
    wh2: "data.pack",
    wh3: "db.pack",
    threeKingdoms: "database.pack",
    attila: "data.pack",
    troy: "data.pack",
    pharaoh: "data.pack",
    dynasties: "data_db.pack",
    rome2: "data_rome2.pack",
    shogun2: "data.exe",
    thrones: "data.pack",
  };
  const baseGamePack = baseGamePackNames[currentGame];
  const modsFromState = useAppSelector((state) => state.app.currentPreset.mods);
  const modsWithBaseGame = modsFromState.some((mod) => mod.name === baseGamePack)
    ? modsFromState.slice()
    : [{ name: baseGamePack, humanName: baseGamePack, path: "" }, ...modsFromState];
  const allMods = modsWithBaseGame.sort((firstMod, secondMod) => {
    if (firstMod.name === baseGamePack) return -1;
    if (secondMod.name === baseGamePack) return 1;
    return collator.compare(firstMod.humanName || firstMod.name, secondMod.humanName || secondMod.name);
  });

  const [selectedPack, setSelectedPack] = useState(data.selectedPack || "");
  const [useCurrentPack, setUseCurrentPack] = useState(data.useCurrentPack || false);

  useEffect(() => setSelectedPack(data.selectedPack || ""), [data.selectedPack]);
  useEffect(() => setUseCurrentPack(data.useCurrentPack || false), [data.useCurrentPack]);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedPack(newValue);
    dispatchNodeDataUpdate(data, { nodeId: id, selectedPack: newValue });
  };

  const handleCheckboxChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setUseCurrentPack(newValue);
    dispatchNodeDataUpdate(data, { nodeId: id, useCurrentPack: newValue });
  };

  return (
    <div className="bg-gray-700 border-2 border-rose-500 rounded-lg p-4 min-w-[220px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-blue-500" data-input-type="PackFiles" />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <select
        value={selectedPack}
        onChange={handleDropdownChange}
        className="w-full max-w-md p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-rose-400"
      >
        <option value="">{localized.nodeEditorSelectPack || "Select a pack..."}</option>
        {allMods.map((mod) => (
          <option key={mod.name} value={mod.name}>
            {mod.humanName || mod.name}
          </option>
        ))}
      </select>

      <div className="mt-2">
        <label className="flex items-center gap-2 cursor-pointer">
          <input type="checkbox" checked={useCurrentPack} onChange={handleCheckboxChange} className="w-4 h-4" />
          <span className="text-xs text-gray-300">
            {localized.nodeEditorWhenInsidePackUseThatPack || "When inside pack use that pack"}
          </span>
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorInput || "Input:"} PackFiles → {localized.nodeEditorOutput || "Output:"} PackFiles
      </div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-green-500" data-output-type="PackFiles" />
    </div>
  );
};

// Custom AllEnabledMods node component
export const AllEnabledModsNode: React.FC<{ data: AllEnabledModsNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [includeBaseGame, setIncludeBaseGame] = React.useState(data.includeBaseGame !== false);

  // Sync state when data.includeBaseGame changes (e.g., when loading a saved graph)
  React.useEffect(() => {
    setIncludeBaseGame(data.includeBaseGame !== false);
  }, [data.includeBaseGame]);

  const handleCheckboxChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setIncludeBaseGame(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, includeBaseGame: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-green-500 rounded-lg p-4 min-w-[250px]">
      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-300 mb-2 p-2 bg-gray-800 rounded border border-green-600">
        {localized.nodeEditorAllEnabledModsDescription || "This node will use all currently enabled mods"}
      </div>

      <div className="mt-3 flex items-center gap-2">
        <input
          type="checkbox"
          id={`includeBaseGame-${id}`}
          checked={includeBaseGame}
          onChange={handleCheckboxChange}
          className="w-4 h-4 cursor-pointer"
        />
        <label htmlFor={`includeBaseGame-${id}`} className="text-xs text-gray-300 cursor-pointer">
          {localized.nodeEditorIncludeBaseGame || "Include Base Game"}
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} PackFiles ({localized.nodeEditorAllEnabledMods || "All Enabled Mods"})
      </div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-green-500" data-output-type="PackFiles" />
    </div>
  );
};

// Custom TableSelection dropdown node component
export const TableSelectionDropdownNode: React.FC<{ data: TableSelectionDropdownNodeData; id: string }> = ({
  data,
  id,
}) => {
  const localized = useLocalizations();
  // nodeEditorDebugLog("tableNames:", data.tableNames);
  const tableNames = data.tableNames || [];
  const [selectedTable, setSelectedTable] = useState(data.selectedTable || "");

  nodeEditorDebugLog("data.selectedTable is", data.selectedTable, "selectedTable is", selectedTable);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedTable(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedTable: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-orange-500 rounded-lg p-4 min-w-[200px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-blue-500" data-input-type="PackFiles" />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} PackFiles</div>

      <select
        value={selectedTable}
        onChange={handleDropdownChange}
        className="w-full max-w-md p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-orange-400"
      >
        <option value="">{localized.nodeEditorSelectTable || "Select a table..."}</option>
        {(tableNames.length > 0 &&
          tableNames.map((tableName) => (
            <option key={tableName} value={tableName}>
              {tableName}
            </option>
          ))) || (
          <option key={selectedTable} value={selectedTable}>
            {selectedTable}
          </option>
        )}
      </select>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} TableSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Custom PackFiles node component with built-in textbox
export const PackFilesNode: React.FC<{ data: PackFilesNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");
  const [useCurrentPack, setUseCurrentPack] = useState(data.useCurrentPack || false);

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleCheckboxChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setUseCurrentPack(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, useCurrentPack: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-blue-500 rounded-lg p-4 min-w-[200px]">
      {/* No input handle: this node reads a pack by name, so nothing upstream feeds it. */}
      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={localized.nodeEditorEnterPackFilesConfiguration || "Enter pack files configuration..."}
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-blue-400"
      />

      <div className="mt-2">
        <label className="flex items-center gap-2 cursor-pointer">
          <input type="checkbox" checked={useCurrentPack} onChange={handleCheckboxChange} className="w-4 h-4" />
          <span className="text-xs text-gray-300">
            {localized.nodeEditorWhenInsidePackUseThatPack || "When inside pack use that pack"}
          </span>
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} PackFiles</div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-green-500" data-output-type="PackFiles" />
    </div>
  );
};

// Custom TableSelection node component that accepts PackedFiles input and outputs TableSelection
export const TableSelectionNode: React.FC<{ data: TableSelectionNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[200px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-blue-500" data-input-type="PackFiles" />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} PackFiles</div>

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={localized.nodeEditorEnterTableSelectionCriteria || "Enter table selection criteria..."}
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-purple-400"
      />

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} TableSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Custom ColumnSelection node component that accepts TableSelection input and outputs ColumnSelection
export const ColumnSelectionNode: React.FC<{ data: ColumnSelectionNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-emerald-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={localized.nodeEditorEnterColumnSelectionCriteria || "Enter column selection criteria..."}
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-emerald-400"
      />

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} ColumnSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-pink-500"
        data-output-type="ColumnSelection"
      />
    </div>
  );
};

// Custom ColumnSelection dropdown node component
export const ColumnSelectionDropdownNode: React.FC<{ data: ColumnSelectionDropdownNodeData; id: string }> = ({
  data,
  id,
}) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [selectedColumn, setSelectedColumn] = useState(data.selectedColumn || "");
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);

  // Sync selectedColumn state with data prop when it changes (e.g., when loading from file)
  React.useEffect(() => {
    if (data.selectedColumn !== undefined && data.selectedColumn !== selectedColumn) {
      setSelectedColumn(data.selectedColumn);
    }
  }, [data.selectedColumn]);

  // Sync columnNames state with data prop when it changes
  React.useEffect(() => {
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
    }
  }, [data.columnNames]);

  // Update column names when connected table changes
  React.useEffect(() => {
    if (data.connectedTableName && data.DBNameToDBVersions) {
      // If columnNames were explicitly provided by the connection handler (e.g. from a generaterows
      // node with a specific tableVersion), trust them rather than re-deriving from defaultTableVersions.
      if (data.columnNames && data.columnNames.length > 0) {
        setColumnNames(data.columnNames);
        return;
      }

      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        // Update the node data with new column names
        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [data.connectedTableName, data.columnNames, id]);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedColumn(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedColumn: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-teal-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <select
        value={selectedColumn}
        onChange={handleDropdownChange}
        className="w-full max-w-sm p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-teal-400"
      >
        <option value="">{localized.nodeEditorSelectColumn || "Select a column..."}</option>
        {columnNames.map((columnName) => (
          <option key={columnName} value={columnName}>
            {columnName}
          </option>
        ))}
      </select>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} ColumnSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-pink-500"
        data-output-type="ColumnSelection"
      />
    </div>
  );
};

// Custom GroupByColumns node component
export const GroupByColumnsNode: React.FC<{ data: GroupByColumnsNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [selectedColumn1, setSelectedColumn1] = useState(data.selectedColumn1 || "");
  const [selectedColumn2, setSelectedColumn2] = useState(data.selectedColumn2 || "");
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [onlyForMultiple, setOnlyForMultiple] = useState(data.onlyForMultiple || false);

  // Update column names when connected table changes
  React.useEffect(() => {
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
      return;
    }
    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        // Update the node data with new column names
        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [data.connectedTableName, data.columnNames, id]);

  const handleDropdown1Change = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedColumn1(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedColumn1: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleDropdown2Change = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedColumn2(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedColumn2: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleOnlyForMultipleChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setOnlyForMultiple(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, onlyForMultiple: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-fuchsia-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <div className="space-y-2">
        <div>
          <label className="text-xs text-gray-300 block mb-1">{localized.nodeEditorColumn1 || "Column 1"}</label>
          <select
            value={selectedColumn1}
            onChange={handleDropdown1Change}
            className="w-full max-w-sm p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-fuchsia-400"
          >
            <option value="">{localized.nodeEditorSelectColumn || "Select a column..."}</option>
            {columnNames.map((columnName) => (
              <option key={columnName} value={columnName}>
                {columnName}
              </option>
            ))}
          </select>
        </div>
        <div>
          <label className="text-xs text-gray-300 block mb-1">{localized.nodeEditorColumn2 || "Column 2"}</label>
          <select
            value={selectedColumn2}
            onChange={handleDropdown2Change}
            className="w-full max-w-sm p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-fuchsia-400"
          >
            <option value="">{localized.nodeEditorSelectColumn || "Select a column..."}</option>
            {columnNames.map((columnName) => (
              <option key={columnName} value={columnName}>
                {columnName}
              </option>
            ))}
          </select>
        </div>
      </div>

      <div className="mt-3">
        <label className="flex items-center text-xs text-gray-300 cursor-pointer">
          <input type="checkbox" checked={onlyForMultiple} onChange={handleOnlyForMultipleChange} className="mr-2" />
          {localized.nodeEditorOnlyForMultiple || "Only For Multiple"}
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} GroupedText</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-fuchsia-500"
        data-output-type="GroupedText"
      />
    </div>
  );
};

// Custom Filter node component that accepts TableSelection input and outputs filtered TableSelection
export const FilterNode: React.FC<{ data: FilterNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [filters, setFilters] = useState<FilterRow[]>(
    data.filters && data.filters.length > 0
      ? data.filters
      : [{ column: "", value: "", not: false, operator: "AND", matchMode: "full" }],
  );
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);

  // Update column names from data.columnNames (set by connection) or from connected table metadata
  React.useEffect(() => {
    // First priority: use columnNames from data (set by connection propagation)
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
      return;
    }

    // Fallback: use connectedTableName metadata
    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        // Update the node data with new column names
        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [data.columnNames, data.connectedTableName, id]);

  const updateFilters = (newFilters: FilterRow[]) => {
    setFilters(newFilters);
    const updateEvent = {
      detail: { nodeId: id, filters: newFilters },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleAddFilter = () => {
    updateFilters([
      ...filters,
      {
        column: "",
        value: "",
        not: false,
        operator: "AND",
        matchMode: getLastFilterMatchMode(filters),
      },
    ]);
  };

  const handleRemoveFilter = (index: number) => {
    const newFilters = filters.filter((_, i) => i !== index);
    updateFilters(
      newFilters.length > 0 ? newFilters : [{ column: "", value: "", not: false, operator: "AND", matchMode: "full" }],
    );
  };

  const handleFilterChange = (index: number, field: keyof FilterRow, value: FilterRow[keyof FilterRow]) => {
    const newFilters = [...filters];
    newFilters[index] = { ...newFilters[index], [field]: value };
    updateFilters(newFilters);
  };

  const filterMatchModeTooltip =
    localized.nodeEditorFilterMatchModeTooltip || "Choose how this condition matches the value.";
  const filterMatchModeLabels: Record<FilterMatchMode, string> = {
    full: localized.nodeEditorFilterMatchModeFull || "Full",
    partial: localized.nodeEditorFilterMatchModePartial || "Partial",
    regex: localized.nodeEditorFilterMatchModeRegex || "Regex",
  };
  const filterMatchModeDescriptions: Record<FilterMatchMode, string> = {
    full:
      localized.nodeEditorFilterMatchModeFullTooltip ||
      "Case-insensitive whole-value matching (the original filter behavior).",
    partial: localized.nodeEditorFilterMatchModePartialTooltip || "Case-insensitive substring matching.",
    regex:
      localized.nodeEditorFilterMatchModeRegexTooltip ||
      "Case-insensitive JavaScript regular expression; matches anywhere unless anchored with ^ or $.",
  };
  const invalidFilterRegex = localized.nodeEditorInvalidFilterRegex || "Invalid regex: {{error}}";

  return (
    <div className="bg-gray-700 border-2 border-yellow-500 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <div className="space-y-2 max-h-96 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
        {filters.map((filter, index) => {
          const matchMode = normalizeFilterMatchMode(filter.matchMode);
          const regexError =
            matchMode === "regex" && filter.value.length > 0 ? getFilterRegexError(filter.value) : undefined;

          return (
            <div key={index} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center gap-2 mb-2">
                <label className="flex shrink-0 items-center gap-1 cursor-pointer">
                  <input
                    type="checkbox"
                    checked={filter.not}
                    onChange={(e) => handleFilterChange(index, "not", e.target.checked)}
                    className="w-3 h-3"
                  />
                  <span className="text-xs text-gray-300">{localized.nodeEditorNot || "NOT"}</span>
                </label>
                {filters.length > 1 && (
                  <button
                    onClick={() => handleRemoveFilter(index)}
                    className="ml-auto shrink-0 text-red-400 hover:text-red-300 text-xs"
                  >
                    {localized.remove || "Remove"}
                  </button>
                )}
                <div
                  className={`ml-auto flex shrink-0 items-center gap-1 rounded border bg-gray-700 px-1 py-1 ${
                    regexError ? "border-red-500" : "border-gray-600"
                  }`}
                >
                  <span className="whitespace-nowrap text-[10px] font-semibold text-gray-300">
                    {localized.nodeEditorMatchLabel || "Match:"}
                  </span>
                  <div
                    className="inline-flex overflow-hidden rounded-full border border-gray-600 bg-gray-800"
                    role="group"
                    aria-label={localized.nodeEditorFilterMatchMode || "Filter match mode"}
                    title={filterMatchModeTooltip}
                  >
                    {FILTER_MATCH_MODES.map((mode) => {
                      const selected = matchMode === mode;
                      return (
                        <button
                          key={mode}
                          type="button"
                          aria-pressed={selected}
                          title={filterMatchModeDescriptions[mode]}
                          onClick={() => handleFilterChange(index, "matchMode", mode)}
                          className={`px-2 py-0.5 text-[10px] leading-none transition-colors focus:outline-hidden focus:ring-1 focus:ring-yellow-400 ${
                            selected ? "bg-yellow-600 text-white" : "text-gray-300 hover:bg-gray-600"
                          }`}
                        >
                          {filterMatchModeLabels[mode]}
                        </button>
                      );
                    })}
                  </div>
                </div>
              </div>

              <div className="mb-1">
                <label className="text-xs text-gray-400 block mb-1">
                  {localized.nodeEditorColumnLabel || "Column:"}
                </label>
                {columnNames.length > 0 ? (
                  <select
                    value={filter.column}
                    onChange={(e) => handleFilterChange(index, "column", e.target.value)}
                    className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded focus:outline-hidden focus:border-yellow-400"
                  >
                    <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
                    {columnNames.map((columnName) => (
                      <option key={columnName} value={columnName}>
                        {columnName}
                      </option>
                    ))}
                  </select>
                ) : (
                  <input
                    type="text"
                    value={filter.column}
                    onChange={(e) => handleFilterChange(index, "column", e.target.value)}
                    placeholder={localized.nodeEditorEnterColumnName || "Enter column name..."}
                    className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded focus:outline-hidden focus:border-yellow-400"
                  />
                )}
              </div>

              <input
                type="text"
                value={filter.value}
                onChange={(e) => handleFilterChange(index, "value", e.target.value)}
                placeholder={localized.nodeEditorFilterValue || "Filter value..."}
                aria-invalid={regexError ? true : undefined}
                className={`w-full p-1 text-xs bg-gray-700 text-white border rounded mb-1 focus:outline-hidden ${
                  regexError ? "border-red-500 focus:border-red-400" : "border-gray-600 focus:border-yellow-400"
                }`}
              />

              {regexError && (
                <div className="mb-1 text-[10px] text-red-300" role="alert">
                  {invalidFilterRegex.replace("{{error}}", regexError)}
                </div>
              )}

              {index < filters.length - 1 && (
                <select
                  value={filter.operator}
                  onChange={(e) => handleFilterChange(index, "operator", e.target.value as "AND" | "OR")}
                  className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded focus:outline-hidden focus:border-yellow-400"
                >
                  <option value="AND">{localized.nodeEditorAnd || "AND"}</option>
                  <option value="OR">{localized.nodeEditorOr || "OR"}</option>
                </select>
              )}
            </div>
          );
        })}
      </div>

      <button
        onClick={handleAddFilter}
        className="mt-2 w-full px-2 py-1 text-xs bg-yellow-600 hover:bg-yellow-700 text-white rounded"
      >
        {localized.nodeEditorAddFilter || "Add Filter"}
      </button>

      <div className="mt-3 flex flex-col gap-2">
        <div className="flex items-center justify-between">
          <div className="text-xs text-gray-400">{localized.nodeEditorMatchLabel || "Match:"}</div>
          <Handle
            type="source"
            position={Position.Right}
            id="match"
            className="w-3 h-3 bg-green-500"
            data-output-type="TableSelection"
            style={{ position: "relative", right: -8, top: 0, transform: "none" }}
          />
        </div>
        <div className="flex items-center justify-between">
          <div className="text-xs text-gray-400">{localized.nodeEditorElseLabel || "Else:"}</div>
          <Handle
            type="source"
            position={Position.Right}
            id="else"
            className="w-3 h-3 bg-red-500"
            data-output-type="TableSelection"
            style={{ position: "relative", right: -8, top: 0, transform: "none" }}
          />
        </div>
      </div>
    </div>
  );
};

// Custom Reference Lookup node component that accepts TableSelection input and outputs filtered TableSelection
export const ReferenceTableLookupNode: React.FC<{ data: ReferenceTableLookupNodeData; id: string }> = ({
  data,
  id,
}) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [selectedReferenceTable, setSelectedReferenceTable] = useState(data.selectedReferenceTable || "");
  const [referenceTableNames, setReferenceTableNames] = useState<string[]>(data.referenceTableNames || []);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [includeBaseGame, setIncludeBaseGame] = useState(data.includeBaseGame !== false);

  // Update reference table names when connected table changes
  React.useEffect(() => {
    nodeEditorDebugLog(
      `ReferenceTableLookupNode ${id}: useEffect triggered, connectedTableName=${
        data.connectedTableName
      }, has DBNameToDBVersions=${!!data.DBNameToDBVersions}`,
    );

    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      nodeEditorDebugLog(
        `ReferenceTableLookupNode ${id}: Found ${tableVersions?.length || 0} version(s) for table ${
          data.connectedTableName
        }`,
      );

      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        // Find all reference columns (columns that reference other tables)
        const referenceTables = new Set<string>();
        for (const field of tableFields) {
          // Check if this field references another table
          // is_reference is an array where [0] is the referenced table name
          if (field.is_reference && field.is_reference.length > 0 && field.is_reference[0]) {
            referenceTables.add(field.is_reference[0]);
          }
        }

        const refTableArray = Array.from(referenceTables).sort();
        nodeEditorDebugLog(
          `ReferenceTableLookupNode ${id}: Found ${refTableArray.length} reference table(s):`,
          refTableArray,
        );
        setReferenceTableNames(refTableArray);

        // Update the node data with reference table names and column names
        const updateEvent = {
          detail: {
            nodeId: id,
            referenceTableNames: refTableArray,
            columnNames: fieldNames,
          },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    } else {
      nodeEditorDebugLog(`ReferenceTableLookupNode ${id}: Missing connectedTableName or DBNameToDBVersions`);
    }
  }, [data.connectedTableName, id]);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedReferenceTable(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedReferenceTable: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleIncludeBaseGameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setIncludeBaseGame(newValue);

    const updateEvent = {
      detail: { nodeId: id, includeBaseGame: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[250px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorReferencedTable || "Referenced Table"}
        </label>
        <select
          value={selectedReferenceTable}
          onChange={handleDropdownChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-purple-400"
        >
          <option value="">{localized.nodeEditorSelectReferencedTable || "Select referenced table..."}</option>
          {referenceTableNames.map((tableName) => (
            <option key={tableName} value={tableName}>
              {tableName}
            </option>
          ))}
        </select>
      </div>

      <div className="mb-2">
        <label className="flex items-center text-xs text-gray-300 cursor-pointer">
          <input
            type="checkbox"
            checked={includeBaseGame}
            onChange={handleIncludeBaseGameChange}
            className="mr-2 w-4 h-4 rounded border-gray-600 bg-gray-800 text-purple-500 focus:ring-purple-400"
          />
          {localized.nodeEditorIncludeBaseGameData || "Include base game data"}
        </label>
      </div>

      {referenceTableNames.length === 0 && data.connectedTableName && (
        <div className="text-xs text-yellow-300 mb-2 p-2 bg-gray-800 rounded">
          {localized.nodeEditorNoReferenceColumnsFound || "No reference columns found in the input table"}
        </div>
      )}

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} TableSelection (
        {localized.nodeEditorReferencedRows || "Referenced Rows"})
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-purple-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Custom ReverseReferenceLookup node component - finds tables that reference the input table
export const ReverseReferenceLookupNode: React.FC<{ data: ReverseReferenceLookupNodeData; id: string }> = ({
  data,
  id,
}) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [selectedReverseTable, setSelectedReverseTable] = useState(data.selectedReverseTable || "");
  const [reverseTableNames, setReverseTableNames] = useState<string[]>(data.reverseTableNames || []);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [includeBaseGame, setIncludeBaseGame] = useState(data.includeBaseGame !== false);

  // Sync selectedReverseTable state with data prop when it changes (e.g., when loading from file)
  React.useEffect(() => {
    if (data.selectedReverseTable !== undefined && data.selectedReverseTable !== selectedReverseTable) {
      setSelectedReverseTable(data.selectedReverseTable);
    }
  }, [data.selectedReverseTable]);

  // Sync reverseTableNames state with data prop when it changes
  React.useEffect(() => {
    if (data.reverseTableNames && data.reverseTableNames.length > 0) {
      setReverseTableNames(data.reverseTableNames);
    }
  }, [data.reverseTableNames]);

  // Sync columnNames state with data prop when it changes
  React.useEffect(() => {
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
    }
  }, [data.columnNames]);

  // Update reverse table names when connected table changes
  React.useEffect(() => {
    nodeEditorDebugLog(
      `ReverseReferenceLookupNode ${id}: useEffect triggered, connectedTableName=${
        data.connectedTableName
      }, has DBNameToDBVersions=${!!data.DBNameToDBVersions}`,
    );

    if (data.connectedTableName && data.DBNameToDBVersions) {
      const inputTableName = data.connectedTableName;
      nodeEditorDebugLog(`ReverseReferenceLookupNode ${id}: Looking for tables that reference ${inputTableName}`);

      // Find all tables that have fields referencing the input table
      const reverseTables = new Set<string>();
      for (const [tableName, tableVersions] of Object.entries(data.DBNameToDBVersions)) {
        if (tableVersions && tableVersions.length > 0) {
          const selectedVersion = getTableVersion(tableName, tableVersions, defaultTableVersions);
          const tableFields = selectedVersion?.fields || [];
          for (const field of tableFields) {
            // Check if this field references the input table
            if (field.is_reference && field.is_reference.length > 0 && field.is_reference[0] === inputTableName) {
              reverseTables.add(tableName);
              break; // Found at least one reference, no need to check more fields
            }
          }
        }
      }

      const reverseTableArray = Array.from(reverseTables).sort();
      nodeEditorDebugLog(
        `ReverseReferenceLookupNode ${id}: Found ${reverseTableArray.length} table(s) that reference ${inputTableName}:`,
        reverseTableArray,
      );
      setReverseTableNames(reverseTableArray);

      // Set column names from the input table
      const tableVersions = data.DBNameToDBVersions[inputTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(inputTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        // Auto-select the reverse table if there's only one option and nothing is selected
        let autoSelectedTable = data.selectedReverseTable;
        if (!autoSelectedTable && reverseTableArray.length === 1) {
          autoSelectedTable = reverseTableArray[0];
          setSelectedReverseTable(autoSelectedTable);
          nodeEditorDebugLog(
            `ReverseReferenceLookupNode ${id}: Auto-selected only available table: ${autoSelectedTable}`,
          );
        }

        // Update the node data with reverse table names and column names
        const updateEvent = {
          detail: {
            nodeId: id,
            reverseTableNames: reverseTableArray,
            columnNames: fieldNames,
            ...(autoSelectedTable && { selectedReverseTable: autoSelectedTable }),
          },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    } else {
      nodeEditorDebugLog(`ReverseReferenceLookupNode ${id}: Missing connectedTableName or DBNameToDBVersions`);
    }
  }, [data.connectedTableName, id]);

  const handleDropdownChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedReverseTable(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, selectedReverseTable: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleIncludeBaseGameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.checked;
    setIncludeBaseGame(newValue);

    const updateEvent = {
      detail: { nodeId: id, includeBaseGame: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-indigo-500 rounded-lg p-4 min-w-[250px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorReverseToTable || "Reverse to Table"}
        </label>
        <select
          value={selectedReverseTable}
          onChange={handleDropdownChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-indigo-400"
        >
          <option value="">{localized.nodeEditorSelectReverseTable || "Select table to reverse to..."}</option>
          {reverseTableNames.map((tableName) => (
            <option key={tableName} value={tableName}>
              {tableName}
            </option>
          ))}
        </select>
      </div>

      <div className="mb-2">
        <label className="flex items-center text-xs text-gray-300 cursor-pointer">
          <input
            type="checkbox"
            checked={includeBaseGame}
            onChange={handleIncludeBaseGameChange}
            className="mr-2 w-4 h-4 rounded border-gray-600 bg-gray-800 text-indigo-500 focus:ring-indigo-400"
          />
          {localized.nodeEditorIncludeBaseGameData || "Include base game data"}
        </label>
      </div>

      {reverseTableNames.length === 0 && data.connectedTableName && (
        <div className="text-xs text-yellow-300 mb-2 p-2 bg-gray-800 rounded">
          {localized.nodeEditorNoReverseTablesFound || "No tables reference the input table"}
        </div>
      )}

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} TableSelection (
        {localized.nodeEditorReferencingRows || "Referencing Rows"})
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-indigo-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Custom NumericAdjustment node component that accepts ColumnSelection input and outputs ChangedColumnSelection
export const NumericAdjustmentNode: React.FC<{ data: NumericAdjustmentNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-yellow-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-pink-500"
        data-input-type="ColumnSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} ColumnSelection</div>

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={
          localized.nodeEditorEnterFormulaUsingX ||
          "Enter a number, or a formula using x (e.g., 10, x + 10, x * 1.5)..."
        }
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-yellow-400"
      />

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} ChangedColumnSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="ChangedColumnSelection"
      />
    </div>
  );
};

// Custom MathMax node component that accepts ChangedColumnSelection and outputs ChangedColumnSelection
export const MathMaxNode: React.FC<{ data: MathMaxNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");

  const handleTextChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-cyan-500"
        data-input-type="ChangedColumnSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} ChangedColumnSelection</div>

      <div>
        <label className="text-xs text-gray-300 block mb-1">{localized.nodeEditorLowestValue || "Lowest Value"}</label>
        <input
          type="text"
          value={textValue}
          onChange={handleTextChange}
          placeholder={localized.nodeEditorEnterValueExample100 || "Enter value (e.g., 100)..."}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-purple-400"
        />
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} ChangedColumnSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="ChangedColumnSelection"
      />
    </div>
  );
};

// Custom MathCeil node component that accepts ChangedColumnSelection and outputs ChangedColumnSelection
export const MathCeilNode: React.FC<{ data: MathCeilNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  return (
    <div className="bg-gray-700 border-2 border-green-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-cyan-500"
        data-input-type="ChangedColumnSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} ChangedColumnSelection</div>

      <div className="text-xs text-gray-300 italic">
        {localized.nodeEditorAppliesMathCeil || "Applies Math.ceil() to all values"}
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} ChangedColumnSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="ChangedColumnSelection"
      />
    </div>
  );
};

// Custom MergeChanges node component that accepts multiple ChangedColumnSelection inputs
export const MergeChangesNode: React.FC<{ data: MergeChangesNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const inputCount = data.inputCount || 2;

  return (
    <div className="bg-gray-700 border-2 border-cyan-500 rounded-lg p-4 min-w-[200px]">
      {/* Multiple input handles */}
      {Array.from({ length: inputCount }).map((_, index) => (
        <Handle
          key={`input-${index}`}
          type="target"
          position={Position.Left}
          id={`input-${index}`}
          style={{ top: `${((index + 1) * 100) / (inputCount + 1)}%` }}
          className="w-3 h-3 bg-cyan-500"
          data-input-type="ChangedColumnSelection"
        />
      ))}

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {inputCount}x ChangedColumnSelection
      </div>

      <div className="text-xs text-gray-300 p-2 bg-gray-800 rounded">
        {localized.nodeEditorMergeChangesDescription || "Merges multiple column changes into a single output"}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} ChangedColumnSelection ({localized.nodeEditorCombined || "Combined"})
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="ChangedColumnSelection"
      />
    </div>
  );
};

// Custom SaveChanges node component that accepts ChangedColumnSelection input
export const SaveChangesNode: React.FC<{ data: SaveChangesNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");
  const [packName, setPackName] = useState(data.packName || "");
  const [packedFileName, setPackedFileName] = useState(data.packedFileName || "");
  const [openInWindows, setOpenInWindows] = useState(!!data.openInWindows);
  const [openInViewer, setOpenInViewer] = useState(!!data.openInViewer);
  const [saveAsMoviePack, setSaveAsMoviePack] = useState(data.saveAsMoviePack ?? false);

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handlePackNameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setPackName(newValue);

    const updateEvent = {
      detail: { nodeId: id, packName: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handlePackedFileNameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setPackedFileName(newValue);

    const updateEvent = {
      detail: { nodeId: id, packedFileName: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-green-500 rounded-lg p-4 min-w-[250px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-cyan-500" data-input-type={data.inputType} />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"}{" "}
        {data.inputType ||
          localized.nodeEditorSaveChangesInputFallbackTypes ||
          "ChangedColumnSelection, Text, or TableSelection"}
      </div>

      <div className="space-y-2">
        <div>
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorPackNameOptional || "Pack name (optional):"}
          </label>
          <input
            type="text"
            value={packName}
            onChange={handlePackNameChange}
            placeholder={localized.nodeEditorLeaveBlankForAutoGeneratedName || "Leave blank for auto-generated name"}
            className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-green-400"
          />
        </div>

        <div>
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorPackedFileNameOptional || "Packed file name (optional):"}
          </label>
          <input
            type="text"
            value={packedFileName}
            onChange={handlePackedFileNameChange}
            placeholder={localized.nodeEditorLeaveBlankForAutoGeneratedName || "Leave blank for auto-generated name"}
            className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-green-400"
          />
        </div>

        <div>
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorAdditionalConfig || "Additional config:"}
          </label>
          <textarea
            value={textValue}
            onChange={handleTextChange}
            placeholder={
              localized.nodeEditorEnterAdditionalSaveConfiguration || "Enter additional save configuration..."
            }
            className="w-full h-16 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-green-400"
          />
        </div>

        <div>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="checkbox"
              checked={openInWindows}
              onChange={(event) => {
                const newValue = event.target.checked;
                setOpenInWindows(newValue);

                const updateEvent = {
                  detail: { nodeId: id, openInWindows: newValue },
                };
                dispatchNodeDataUpdate(data, updateEvent.detail);
              }}
              className="w-4 h-4"
            />
            <span className="text-xs text-gray-300">
              {localized.nodeEditorOpenFileInWindows || "Open file in Windows"}
            </span>
          </label>

          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="checkbox"
              checked={openInViewer}
              onChange={(event) => {
                const newValue = event.target.checked;
                setOpenInViewer(newValue);
                dispatchNodeDataUpdate(data, { nodeId: id, openInViewer: newValue });
              }}
              className="w-4 h-4"
            />
            <span className="text-xs text-gray-300">
              {localized.nodeEditorOpenFileInViewer || "Open pack in the viewer"}
            </span>
          </label>

          <label
            className="flex items-center gap-2 cursor-pointer"
            title={
              localized.nodeEditorSaveAsMoviePackTooltip ||
              "When stored in the game's data folder, movie packs load automatically and do not need to be enabled in the mod list."
            }
          >
            <input
              type="checkbox"
              checked={saveAsMoviePack}
              onChange={(event) => {
                const newValue = event.target.checked;
                setSaveAsMoviePack(newValue);
                dispatchNodeDataUpdate(data, { nodeId: id, saveAsMoviePack: newValue });
              }}
              className="w-4 h-4"
            />
            <span className="text-xs text-gray-300">{localized.nodeEditorSaveAsMoviePack || "Save as movie pack"}</span>
          </label>
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorFinalSaveOperation || "Final save operation"}
      </div>
    </div>
  );
};

// Custom GetCounterColumn node component
export const GetCounterColumnNode: React.FC<{ data: GetCounterColumnNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [selectedTable, setSelectedTable] = useState(data.selectedTable || "");
  const [selectedColumn, setSelectedColumn] = useState(data.selectedColumn || "");
  const [newColumnName, setNewColumnName] = useState(data.newColumnName || "");
  const [tableNames, setTableNames] = useState<string[]>(data.tableNames || []);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [inputColumnNames, setInputColumnNames] = useState<string[]>([]);

  // Sync state with data prop changes
  React.useEffect(() => {
    if (data.selectedTable !== undefined) setSelectedTable(data.selectedTable);
    if (data.selectedColumn !== undefined) setSelectedColumn(data.selectedColumn);
    if (data.newColumnName !== undefined) setNewColumnName(data.newColumnName);
    if (data.tableNames !== undefined) setTableNames(data.tableNames);
    if (data.columnNames !== undefined) setColumnNames(data.columnNames);
  }, [data.selectedTable, data.selectedColumn, data.newColumnName, data.tableNames, data.columnNames]);

  // Update column names when selected table changes
  React.useEffect(() => {
    if (selectedTable && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[selectedTable];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(selectedTable, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        // Filter to only numeric columns
        const numericFields = tableFields.filter(
          (field) =>
            field.field_type === "I32" ||
            field.field_type === "I64" ||
            field.field_type === "F32" ||
            field.field_type === "F64",
        );
        const fieldNames = numericFields.map((field) => field.name);
        setColumnNames(fieldNames);

        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [selectedTable, data.DBNameToDBVersions, id]);

  const handleTableChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedTable(newValue);
    setSelectedColumn(""); // Reset column selection when table changes

    const updateEvent = {
      detail: { nodeId: id, selectedTable: newValue, selectedColumn: "" },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleColumnChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setSelectedColumn(newValue);

    const updateEvent = {
      detail: { nodeId: id, selectedColumn: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleNewColumnNameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setNewColumnName(newValue);
    setInputColumnNames([newValue]);

    const updateEvent = {
      detail: { nodeId: id, newColumnName: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  // Sync inputColumnNames to node data whenever it changes (to persist when saved)
  React.useEffect(() => {
    if (inputColumnNames.length > 0 && JSON.stringify(inputColumnNames) !== JSON.stringify(data.inputColumnNames)) {
      nodeEditorDebugLog(`[GetCounterColumn ${id}] Syncing inputColumnNames to node data:`, inputColumnNames);
      dispatchNodeDataUpdate(data, { nodeId: id, inputColumnNames });
    }
  }, [inputColumnNames, id]);

  return (
    <div className="bg-gray-700 border-2 border-teal-600 rounded-lg p-4 min-w-[250px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-blue-500" data-input-type="PackFiles" />

      <div className="text-white font-medium text-sm mb-2">
        {data.label || localized.nodeEditorGetCounterColumn || "Get Counter Column"}
      </div>

      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} PackFiles</div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">{localized.nodeEditorTableLabel || "Table:"}</label>
        <select
          value={selectedTable}
          onChange={handleTableChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-teal-400"
        >
          <option value="">{localized.nodeEditorSelectTable || "Select a table..."}</option>
          {tableNames.map((tableName) => (
            <option key={tableName} value={tableName}>
              {tableName}
            </option>
          ))}
        </select>
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorNumericColumnLabel || "Numeric Column:"}
        </label>
        <select
          value={selectedColumn}
          onChange={handleColumnChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-teal-400"
          disabled={!selectedTable}
        >
          <option value="">{localized.nodeEditorSelectColumn || "Select a column..."}</option>
          {columnNames.map((columnName) => (
            <option key={columnName} value={columnName}>
              {columnName}
            </option>
          ))}
        </select>
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorNewColumnNameLabel || "New Column Name:"}
        </label>
        <input
          type="text"
          value={newColumnName}
          onChange={handleNewColumnNameChange}
          placeholder={localized.nodeEditorCounterValueExample || "e.g., counter_value"}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-teal-400"
        />
      </div>

      <div className="text-xs text-gray-300 italic my-2">
        {localized.nodeEditorCollectsValuesDescription || "Collects values from selected column across all tables"}
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} TableSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Custom DumpToTSV node component that exports table data to TSV file
export const DumpToTSVNode: React.FC<{ data: DumpToTSVNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [filename, setFilename] = useState(data.filename || "");
  const [openInWindows, setOpenInWindows] = useState(!!data.openInWindows);

  const handleFilenameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setFilename(newValue);

    const updateEvent = {
      detail: { nodeId: id, filename: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-blue-500 rounded-lg p-4 min-w-[250px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection,ChangedColumnSelection"
      />

      <div className="text-white font-medium text-sm mb-2">
        {data.label || localized.nodeEditorDumpToTSV || "Dump to TSV"}
      </div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} TableSelection / ChangedColumnSelection
      </div>

      <div>
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorFilenameOptional || "Filename (optional):"}
        </label>
        <input
          type="text"
          value={filename}
          onChange={handleFilenameChange}
          placeholder={localized.nodeEditorLeaveBlankForAutoGeneratedName || "Leave blank for auto-generated name"}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-blue-400"
        />
      </div>

      <div className="mt-2">
        <label className="flex items-center gap-2 cursor-pointer">
          <input
            type="checkbox"
            checked={openInWindows}
            onChange={(event) => {
              const newValue = event.target.checked;
              setOpenInWindows(newValue);

              const updateEvent = {
                detail: { nodeId: id, openInWindows: newValue },
              };
              dispatchNodeDataUpdate(data, updateEvent.detail);
            }}
            className="w-4 h-4"
          />
          <span className="text-xs text-gray-300">
            {localized.nodeEditorOpenFileInWindows || "Open file in Windows"}
          </span>
        </label>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorExportsToTSVForInspection || "Exports to TSV for inspection"}
      </div>
    </div>
  );
};

// Custom TextSurround node component that accepts Text, Text Lines, or GroupedText input and outputs the same type
export const TextSurroundNode: React.FC<{ data: TextSurroundNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");
  const [groupedTextSelection, setGroupedTextSelection] = useState<"Text" | "Text Lines">(
    data.groupedTextSelection || "Text",
  );

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleGroupedTextSelectionChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value as "Text" | "Text Lines";
    setGroupedTextSelection(newValue);

    // Update the node data through the editor action bridge
    // Also update the outputType to match the selection
    const updateEvent = {
      detail: { nodeId: id, groupedTextSelection: newValue, outputType: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const isGroupedTextInput = data.inputType === "GroupedText";

  return (
    <div className="bg-gray-700 border-2 border-rose-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-amber-500"
        data-input-type={data.inputType}
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"}{" "}
        {data.inputType || localized.nodeEditorTextInputTypeFallback || "Text, Text Lines, or GroupedText"}
      </div>

      {isGroupedTextInput && (
        <div className="mb-2">
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorUseFromGroupedText || "Use from GroupedText:"}
          </label>
          <select
            value={groupedTextSelection}
            onChange={handleGroupedTextSelectionChange}
            className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-rose-400"
          >
            <option value="Text">{localized.nodeEditorText || "Text"}</option>
            <option value="Text Lines">{localized.nodeEditorTextLines || "Text Lines"}</option>
          </select>
        </div>
      )}

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={localized.nodeEditorEnterSurroundTextConfiguration || "Enter surround text configuration..."}
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-rose-400"
      />

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"}{" "}
        {isGroupedTextInput
          ? localized.nodeEditorGroupedText || "GroupedText"
          : data.outputType === "Text Lines"
            ? localized.nodeEditorTextLines || "Text Lines"
            : data.outputType === "Text"
              ? localized.nodeEditorText || "Text"
              : data.outputType || localized.nodeEditorTextOrTextLines || "Text or Text Lines"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-amber-500"
        data-output-type={data.outputType}
      />
    </div>
  );
};

// Custom AppendText node component that accepts Text, Text Lines, or GroupedText input and outputs the same type
export const AppendTextNode: React.FC<{ data: AppendTextNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [beforeText, setBeforeText] = useState(data.beforeText || "");
  const [afterText, setAfterText] = useState(data.afterText || "");
  const [groupedTextSelection, setGroupedTextSelection] = useState<"Text" | "Text Lines">(
    data.groupedTextSelection || "Text",
  );

  const handleBeforeTextChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setBeforeText(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, beforeText: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleAfterTextChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setAfterText(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, afterText: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleGroupedTextSelectionChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value as "Text" | "Text Lines";
    setGroupedTextSelection(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, groupedTextSelection: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const isGroupedTextInput = data.inputType === "GroupedText";

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-amber-500"
        data-input-type={data.inputType}
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"}{" "}
        {data.inputType || localized.nodeEditorTextInputTypeFallback || "Text, Text Lines, or GroupedText"}
      </div>

      {isGroupedTextInput && (
        <div className="mb-2">
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorUseFromGroupedText || "Use from GroupedText:"}
          </label>
          <select
            value={groupedTextSelection}
            onChange={handleGroupedTextSelectionChange}
            className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-purple-400"
          >
            <option value="Text">{localized.nodeEditorText || "Text"}</option>
            <option value="Text Lines">{localized.nodeEditorTextLines || "Text Lines"}</option>
          </select>
        </div>
      )}

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorBeforeTextLabel || "Before Text:"}
        </label>
        <input
          type="text"
          value={beforeText}
          onChange={handleBeforeTextChange}
          placeholder={localized.nodeEditorTextToAddBefore || "Text to add before..."}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-purple-400"
        />
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorAfterTextLabel || "After Text:"}
        </label>
        <input
          type="text"
          value={afterText}
          onChange={handleAfterTextChange}
          placeholder={localized.nodeEditorTextToAddAfter || "Text to add after..."}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-purple-400"
        />
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"}{" "}
        {isGroupedTextInput
          ? localized.nodeEditorGroupedText || "GroupedText"
          : data.outputType === "Text Lines"
            ? localized.nodeEditorTextLines || "Text Lines"
            : data.outputType === "Text"
              ? localized.nodeEditorText || "Text"
              : data.outputType || localized.nodeEditorTextOrTextLines || "Text or Text Lines"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-amber-500"
        data-output-type={data.outputType}
      />
    </div>
  );
};

// Custom TextJoin node component that accepts Text Lines or GroupedText input and outputs Text
export const TextJoinNode: React.FC<{ data: TextJoinNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [textValue, setTextValue] = useState(data.textValue || "");
  const [groupedTextSelection, setGroupedTextSelection] = useState<"Text" | "Text Lines">(
    data.groupedTextSelection || "Text Lines",
  );

  const handleTextChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setTextValue(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, textValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleGroupedTextSelectionChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value as "Text" | "Text Lines";
    setGroupedTextSelection(newValue);

    // Update the node data through the editor action bridge
    const updateEvent = {
      detail: { nodeId: id, groupedTextSelection: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const isGroupedTextInput = data.inputType === "GroupedText";

  return (
    <div className="bg-gray-700 border-2 border-sky-500 rounded-lg p-4 min-w-[200px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-lime-500" data-input-type={data.inputType} />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"}{" "}
        {data.inputType || localized.nodeEditorTextLinesOrGroupedText || "Text Lines or GroupedText"}
      </div>

      {isGroupedTextInput && (
        <div className="mb-2">
          <label className="text-xs text-gray-300 block mb-1">
            {localized.nodeEditorUseFromGroupedText || "Use from GroupedText:"}
          </label>
          <select
            value={groupedTextSelection}
            onChange={handleGroupedTextSelectionChange}
            className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-sky-400"
          >
            <option value="Text">{localized.nodeEditorText || "Text"}</option>
            <option value="Text Lines">{localized.nodeEditorTextLines || "Text Lines"}</option>
          </select>
        </div>
      )}

      <textarea
        value={textValue}
        onChange={handleTextChange}
        placeholder={localized.nodeEditorEnterJoinConfiguration || "Enter join configuration (separator, etc.)..."}
        className="w-full h-20 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-sky-400"
      />

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorText || "Text"}
      </div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-violet-500" data-output-type="Text" />
    </div>
  );
};

// Custom GroupedColumnsToText node component that accepts GroupedText and outputs formatted Text
export const GroupedColumnsToTextNode: React.FC<{ data: GroupedColumnsToTextNodeData; id: string }> = ({
  data,
  id,
}) => {
  const localized = useLocalizations();
  const [pattern, setPattern] = useState(data.pattern || "{0}: {1}");
  const [joinSeparator, setJoinSeparator] = useState(data.joinSeparator || "\\n");

  const handlePatternChange = (event: React.ChangeEvent<HTMLTextAreaElement>) => {
    const newValue = event.target.value;
    setPattern(newValue);

    const updateEvent = {
      detail: { nodeId: id, pattern: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleJoinSeparatorChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setJoinSeparator(newValue);

    const updateEvent = {
      detail: { nodeId: id, joinSeparator: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-emerald-500 rounded-lg p-4 min-w-[250px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-fuchsia-500" data-input-type="GroupedText" />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>

      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorGroupedText || "GroupedText"}
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorPatternKeyValuesLabel || "Pattern ({0} = key, {1} = values):"}
        </label>
        <textarea
          value={pattern}
          onChange={handlePatternChange}
          placeholder="{0}: {1}"
          className="w-full h-16 p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded resize-none focus:outline-hidden focus:border-emerald-400"
        />
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorJoinSeparatorUseNewlineLabel || "Join separator (use \\n for newline):"}
        </label>
        <input
          type="text"
          value={joinSeparator}
          onChange={handleJoinSeparatorChange}
          placeholder="\n"
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-emerald-400"
        />
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorText || "Text"}
      </div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-violet-500" data-output-type="Text" />
    </div>
  );
};

// Index Table Node - Creates indexed version of a table by key column(s)
export const IndexTableNode: React.FC<{ data: IndexTableNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [indexColumns, setIndexColumns] = useState<string[]>(data.indexColumns || []);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.indexColumns) {
      setIndexColumns(data.indexColumns);
    }
  }, [data.indexColumns]);

  // Update column names when connected table changes
  React.useEffect(() => {
    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];

        // Prefer explicitly-provided columnNames (e.g. from generaterows with a specific tableVersion)
        const fieldNames =
          data.columnNames && data.columnNames.length > 0 ? data.columnNames : tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);

        // Auto-select key columns if no selection exists (uses schema metadata regardless)
        if (indexColumns.length === 0) {
          const keyColumns = tableFields.filter((field) => field.is_key).map((field) => field.name);
          if (keyColumns.length > 0) {
            setIndexColumns(keyColumns);
            const updateEvent2 = {
              detail: { nodeId: id, indexColumns: keyColumns },
            };
            dispatchNodeDataUpdate(data, updateEvent2.detail);
          }
        }
      }
    }
  }, [data.connectedTableName, data.columnNames, id]);

  const handleColumnToggle = (columnName: string) => {
    const newIndexColumns = indexColumns.includes(columnName)
      ? indexColumns.filter((col) => col !== columnName)
      : [...indexColumns, columnName];

    setIndexColumns(newIndexColumns);
    const updateEvent = {
      detail: { nodeId: id, indexColumns: newIndexColumns },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-600 rounded-lg p-4 min-w-[250px] max-w-[300px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">{localized.nodeEditorInput || "Input:"} TableSelection</div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorIndexColumnsSelectMultipleLabel || "Index Columns (select multiple):"}
        </label>
        <div
          className="max-h-40 overflow-y-auto bg-gray-800 border border-gray-600 rounded p-2 scrollable-node-content"
          onWheel={stopWheelPropagation}
        >
          {columnNames.length === 0 ? (
            <div className="text-xs text-gray-500 italic">
              {localized.nodeEditorConnectTableToSeeColumns || "Connect a table to see columns"}
            </div>
          ) : (
            columnNames.map((columnName) => (
              <label key={columnName} className="flex items-center gap-2 cursor-pointer hover:bg-gray-700 p-1 rounded">
                <input
                  type="checkbox"
                  checked={indexColumns.includes(columnName)}
                  onChange={() => handleColumnToggle(columnName)}
                  className="w-3 h-3"
                />
                <span className="text-xs text-white">{columnName}</span>
              </label>
            ))
          )}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorSelectedLabel || "Selected:"} {indexColumns.length}{" "}
        {localized.nodeEditorColumnsCountSuffix || "column(s)"}
      </div>
      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorIndexedTable || "IndexedTable"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-purple-600"
        data-output-type="IndexedTable"
      />
    </div>
  );
};

// Lookup Node - Performs lookups/joins using indexed tables
export const LookupNode: React.FC<{ data: LookupNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [lookupColumn, setLookupColumn] = useState(data.lookupColumn || "");
  const [indexJoinColumn, setIndexJoinColumn] = useState(data.indexJoinColumn || data.indexColumns?.[0] || "");
  const [joinType, setJoinType] = useState<LookupNodeData["joinType"]>(data.joinType || "inner");
  const [columnNames, setColumnNames] = useState<string[]>(
    data.columnNames ? Array.from(new Set(data.columnNames)) : [],
  );
  const [sourceColumnNames, setSourceColumnNames] = useState<string[]>([]);
  const [indexedColumnNames, setIndexedColumnNames] = useState<string[]>([]);
  const [isIndexedTableInput, setIsIndexedTableInput] = useState(true);
  const [schemaWarning, setSchemaWarning] = useState<string>("");

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.lookupColumn !== undefined) setLookupColumn(data.lookupColumn);
    if (data.joinType !== undefined) setJoinType(data.joinType);
    if (data.indexJoinColumn !== undefined) {
      setIndexJoinColumn(data.indexJoinColumn);
    } else if (data.indexColumns && data.indexColumns.length > 0) {
      // Fallback: use first element of indexColumns if indexJoinColumn not set
      setIndexJoinColumn(data.indexColumns[0]);
    }
  }, [data.lookupColumn, data.joinType, data.indexJoinColumn, data.indexColumns]);

  // Detect whether the input-index connection is from IndexedTable or TableSelection
  React.useEffect(() => {
    // Check if we have indexColumns set (indicates TableSelection input with auto-indexing)
    const hasIndexColumns = !!(data.indexColumns && data.indexColumns.length > 0);
    // Or check if indexedInputType is explicitly TableSelection
    const inputTypeIsTableSelection = data.indexedInputType === "TableSelection";

    setIsIndexedTableInput(!hasIndexColumns && !inputTypeIsTableSelection);
  }, [data.indexColumns, data.indexedInputType]);

  // Ensure outputType is synced with joinType on mount
  React.useEffect(() => {
    const expectedOutputType = joinType === "nested" ? "NestedTableSelection" : "TableSelection";
    if (data.outputType !== expectedOutputType) {
      const updateEvent = {
        detail: { nodeId: id, outputType: expectedOutputType },
      };
      dispatchNodeDataUpdate(data, updateEvent.detail);
    }
  }, [joinType, data.outputType, id]);

  // Ensure inputType is always correct, but allow indexedInputType to be either IndexedTable or TableSelection
  React.useEffect(() => {
    const needsUpdate = data.inputType !== "TableSelection";

    if (needsUpdate) {
      const updateEvent = {
        detail: {
          nodeId: id,
          inputType: "TableSelection",
        },
      };
      dispatchNodeDataUpdate(data, updateEvent.detail);
    }
  }, [data.inputType, id]);

  // Track source table column names (from input-source connection)
  React.useEffect(() => {
    // Prefer sourceInputColumns (from connection) over everything else
    // This ensures we get the actual output columns from the connected node,
    // including new columns from addnewcolumn, transformations, etc.
    if (data.sourceInputColumns && data.sourceInputColumns.length > 0) {
      setSourceColumnNames(data.sourceInputColumns);
      return;
    }

    // Fallback to schema-based extraction for direct table connections
    const inputColumns = data.columnNames;

    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setSourceColumnNames(fieldNames);
      } else if (inputColumns && inputColumns.length > 0) {
        // For synthetic tables, just use the input columns directly
        setSourceColumnNames(inputColumns);
      }
    } else if (inputColumns && inputColumns.length > 0) {
      // If no DBNameToDBVersions at all, use input columns as-is
      setSourceColumnNames(inputColumns);
    }
  }, [data.connectedTableName, data.sourceInputColumns]);

  // Track indexed table column names (from input-index connection)
  React.useEffect(() => {
    // Use indexedTableColumns if already provided from connection (new way - TableSelection)
    if (data.indexedTableColumns && data.indexedTableColumns.length > 0) {
      setIndexedColumnNames(data.indexedTableColumns);
      return;
    }

    // Use indexedTableColumnNames if already provided from connection (old way - IndexedTable)
    if (data.indexedTableColumnNames && data.indexedTableColumnNames.length > 0) {
      setIndexedColumnNames(data.indexedTableColumnNames);
      return;
    }

    // Otherwise look up from indexedTableName using DBNameToDBVersions
    const indexedTableName = data.indexedTableName || data.connectedIndexTableName;
    if (indexedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[indexedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(indexedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setIndexedColumnNames(fieldNames);
        return;
      }
    }

    // Fallback: extract from columnNames by removing the source table prefix
    // This handles the case where we loaded from JSON and lost the metadata
    if (indexedColumnNames.length === 0 && data.columnNames && data.columnNames.length > 0 && data.connectedTableName) {
      const sourcePrefix = `${data.connectedTableName}_`;
      // Get columns that don't have the source prefix (these are from the indexed table)
      const indexedColsWithPrefix = data.columnNames.filter(
        (col: string) => !col.startsWith(sourcePrefix) && !col.startsWith("agg_"),
      );

      if (indexedColsWithPrefix.length > 0) {
        // Extract the table name from the first column
        // Pattern: tablename_columnname where tablename ends with _tables
        const firstCol = indexedColsWithPrefix[0];
        const tableMatch = firstCol.match(/^(.+?_tables)_/);
        if (tableMatch) {
          const extractedTableName = tableMatch[1];
          // Update indexedTableName if not already set
          if (!data.indexedTableName) {
            const updateEvent = {
              detail: { nodeId: id, indexedTableName: extractedTableName },
            };
            dispatchNodeDataUpdate(data, updateEvent.detail);
          }
        }

        // Strip the table prefix from each column
        const indexedCols = indexedColsWithPrefix.map((col: string) => {
          const match = col.match(/^.+?_tables_(.+)$/);
          return match ? match[1] : col;
        });

        setIndexedColumnNames(indexedCols);
      }
    }
  }, [
    data.connectedIndexTableName,
    data.indexedTableColumnNames,
    data.indexedTableColumns,
    data.indexedTableName,
    data.columnNames,
    data.connectedTableName,
    indexedColumnNames.length,
  ]);

  // Compute output column names based on join type
  React.useEffect(() => {
    let newColumns: string[] = [];

    if (joinType === "nested" || joinType === "anti") {
      // Nested and anti joins output only source columns.
      if (sourceColumnNames.length > 0) {
        newColumns = sourceColumnNames;
      }
    } else {
      // For inner/left/cross joins, output is prefixed source + prefixed indexed columns.
      if (sourceColumnNames.length > 0 && indexedColumnNames.length > 0) {
        const sourceTableName = data.connectedTableName || "source";
        const indexedTableName = data.indexedTableName || data.connectedIndexTableName || "indexed";

        const prefixedSourceColumns = sourceColumnNames.map((col) => `${sourceTableName}_${col}`);
        const prefixedIndexedColumns = indexedColumnNames.map((col) => `${indexedTableName}_${col}`);
        newColumns = [...prefixedSourceColumns, ...prefixedIndexedColumns];
      } else if (sourceColumnNames.length > 0) {
        // Fallback: just use source columns if indexed not available yet
        newColumns = sourceColumnNames;
      }
    }

    // Only update if the columns have actually changed
    if (newColumns.length > 0) {
      // Deduplicate columns to prevent accumulation
      const uniqueColumns = Array.from(new Set(newColumns));

      const columnsChanged =
        uniqueColumns.length !== columnNames.length || uniqueColumns.some((col, idx) => col !== columnNames[idx]);

      if (columnsChanged) {
        setColumnNames(uniqueColumns);
        const updateEvent = {
          detail: { nodeId: id, columnNames: uniqueColumns },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [
    sourceColumnNames,
    indexedColumnNames,
    joinType,
    data.connectedTableName,
    data.indexedTableName,
    data.connectedIndexTableName,
    columnNames,
    id,
  ]);

  // Validate schema relationships and show warning if no foreign key reference exists
  React.useEffect(() => {
    // Clear warning if we don't have all the required information
    if (!lookupColumn || !indexJoinColumn || !data.connectedTableName || !data.DBNameToDBVersions) {
      setSchemaWarning("");
      return;
    }

    const indexedTableName = data.indexedTableName || data.connectedIndexTableName;
    if (!indexedTableName) {
      setSchemaWarning("");
      return;
    }

    // Look up the source table schema
    const sourceTableVersions = data.DBNameToDBVersions[data.connectedTableName];
    if (!sourceTableVersions || sourceTableVersions.length === 0) {
      setSchemaWarning("");
      return;
    }

    const defaultVersion = getTableVersion(data.connectedTableName, sourceTableVersions, defaultTableVersions);
    const version = defaultVersion ?? sourceTableVersions[0];
    // Find the lookup column in the source table schema
    const lookupField = version.fields?.find((field) => field.name === lookupColumn);
    if (!lookupField) {
      setSchemaWarning("");
      return;
    }

    const indexedTableVersions = data.DBNameToDBVersions[indexedTableName];
    const indexedVersion =
      indexedTableVersions && indexedTableVersions.length > 0
        ? (getTableVersion(indexedTableName, indexedTableVersions, defaultTableVersions) ?? indexedTableVersions[0])
        : undefined;
    const indexedField = indexedVersion?.fields?.find((field) => field.name === indexJoinColumn);
    const referenceValidation = validateLookupSchemaReference({
      lookupField,
      indexedField,
      sourceTableName: data.connectedTableName,
      lookupColumn,
      indexedTableName,
      indexJoinColumn,
    });

    if (!referenceValidation.hasValidReference) {
      if (referenceValidation.lookupHasReferences) {
        if (referenceValidation.lookupReferencesIndexedTable) {
          const template =
            localized.nodeEditorWarningColumnReferencesTableButNotColumn ||
            'Warning: Column "{{lookupColumn}}" references table "{{indexedTableName}}", but not column "{{indexJoinColumn}}". Expected reference columns: {{referencedColumns}}';
          setSchemaWarning(
            template
              .replace("{{lookupColumn}}", lookupColumn)
              .replace("{{indexedTableName}}", indexedTableName)
              .replace("{{indexJoinColumn}}", indexJoinColumn)
              .replace("{{referencedColumns}}", referenceValidation.lookupReferencedColumns.join(", ")),
          );
        } else {
          const template =
            localized.nodeEditorWarningColumnDoesNotHaveSchemaReferenceToTable ||
            'Warning: Column "{{lookupColumn}}" does not have a schema reference to table "{{indexedTableName}}". This join may produce unexpected results.';
          setSchemaWarning(
            template.replace("{{lookupColumn}}", lookupColumn).replace("{{indexedTableName}}", indexedTableName),
          );
        }
      } else {
        const template =
          localized.nodeEditorWarningColumnDoesNotHaveAnySchemaReferences ||
          'Warning: Column "{{lookupColumn}}" does not have any schema references. This join may produce unexpected results.';
        setSchemaWarning(template.replace("{{lookupColumn}}", lookupColumn));
      }
    } else {
      setSchemaWarning("");
    }
  }, [
    lookupColumn,
    indexJoinColumn,
    data.connectedTableName,
    data.indexedTableName,
    data.connectedIndexTableName,
    data.DBNameToDBVersions,
    defaultTableVersions,
    localized,
  ]);

  const handleLookupColumnChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setLookupColumn(newValue);
    const updateEvent = {
      detail: { nodeId: id, lookupColumn: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleIndexJoinColumnChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setIndexJoinColumn(newValue);
    const updateEvent = {
      detail: { nodeId: id, indexJoinColumn: newValue, indexColumns: [newValue] },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleJoinTypeChange = (newType: LookupNodeData["joinType"]) => {
    setJoinType(newType);
    const newOutputType = newType === "nested" ? "NestedTableSelection" : "TableSelection";
    const updateEvent = {
      detail: { nodeId: id, joinType: newType, outputType: newOutputType },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const outputType = joinType === "nested" ? "NestedTableSelection" : "TableSelection";

  return (
    <div className="bg-gray-700 border-2 border-cyan-500 rounded-lg p-4 min-w-[250px] max-w-[300px]">
      <Handle
        type="target"
        position={Position.Left}
        id="input-source"
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
        style={{ top: "30%", position: "absolute", left: -6 }}
      />
      <Handle
        type="target"
        position={Position.Left}
        id="input-index"
        className="w-3 h-3 bg-purple-600"
        data-input-type="IndexedTable"
        style={{ top: "70%", position: "absolute", left: -6 }}
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        <div>{localized.nodeEditorSourceLabel || "Source:"} TableSelection</div>
        <div>
          {localized.nodeEditorIndexLabel || "Index:"}{" "}
          {isIndexedTableInput ? localized.nodeEditorIndexedTable || "IndexedTable" : "TableSelection"}
        </div>
      </div>

      {joinType !== "cross" && (
        <>
          {isIndexedTableInput ? (
            // Single dropdown for IndexedTable input (old way)
            <div className="mb-2">
              <label className="text-xs text-gray-300 block mb-1">
                {localized.nodeEditorLookupColumnLabel || "Lookup Column:"}
              </label>
              <select
                value={lookupColumn}
                onChange={handleLookupColumnChange}
                className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-cyan-400"
              >
                <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
                {sourceColumnNames.map((columnName) => (
                  <option key={columnName} value={columnName}>
                    {columnName}
                  </option>
                ))}
              </select>
            </div>
          ) : (
            // Two dropdowns for TableSelection input (new way)
            <>
              <div className="mb-2">
                <label className="text-xs text-gray-300 block mb-1">
                  {localized.nodeEditorSourceColumnLabel || "Source Column:"}
                </label>
                <select
                  value={lookupColumn}
                  onChange={handleLookupColumnChange}
                  className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-cyan-400"
                >
                  <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
                  {sourceColumnNames.map((columnName) => (
                    <option key={columnName} value={columnName}>
                      {columnName}
                    </option>
                  ))}
                </select>
              </div>

              <div className="mb-2">
                <label className="text-xs text-gray-300 block mb-1">
                  {localized.nodeEditorIndexColumnLabel || "Index Column:"}
                </label>
                <select
                  value={indexJoinColumn}
                  onChange={handleIndexJoinColumnChange}
                  className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-cyan-400"
                >
                  <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
                  {indexedColumnNames.map((columnName) => (
                    <option key={columnName} value={columnName}>
                      {columnName}
                    </option>
                  ))}
                </select>
              </div>
            </>
          )}
        </>
      )}

      {schemaWarning && (
        <div className="mb-3 p-2 bg-yellow-900 border border-yellow-600 rounded text-xs text-yellow-200">
          {schemaWarning}
        </div>
      )}

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">{localized.nodeEditorJoinTypeLabel || "Join Type:"}</label>
        <div className="space-y-1">
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={joinType === "inner"}
              onChange={() => handleJoinTypeChange("inner")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorInnerJoin || "Inner Join"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={joinType === "left"}
              onChange={() => handleJoinTypeChange("left")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorLeftJoin || "Left Join"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={joinType === "anti"}
              onChange={() => handleJoinTypeChange("anti")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">
              {localized.nodeEditorAntiJoin || "Only source rows without a match"}
            </span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={joinType === "nested"}
              onChange={() => handleJoinTypeChange("nested")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorNestedJoin || "Nested (1-to-many)"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={joinType === "cross"}
              onChange={() => handleJoinTypeChange("cross")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">
              {localized.nodeEditorCrossJoin || "Cross Join (Cartesian Product)"}
            </span>
          </label>
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"}{" "}
        {outputType === "NestedTableSelection"
          ? localized.nodeEditorNestedTableSelection || "NestedTableSelection"
          : localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle type="source" position={Position.Right} className="w-3 h-3 bg-cyan-500" data-output-type={outputType} />
    </div>
  );
};

// Flatten Nested Node - Expands nested table selections into flat rows
export const FlattenNestedNode: React.FC<{ data: FlattenNestedNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  return (
    <div className="bg-gray-700 border-2 border-gray-400 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-cyan-500"
        data-input-type="NestedTableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorNestedTableSelection || "NestedTableSelection"}
      </div>

      <div className="text-xs text-gray-300 italic my-3">
        {localized.nodeEditorFlattenNestedDescription || "Expands nested arrays into separate flat rows"}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Combine Same Tables Node - Merges entries for the same table while preserving row order
export const CombineSameTablesNode: React.FC<{ data: CombineSameTablesNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  return (
    <div className="bg-gray-700 border-2 border-orange-500 rounded-lg p-4 min-w-[200px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <div className="text-xs text-gray-300 italic my-3">
        {localized.nodeEditorCombineSameTablesDescription ||
          "Entries for the same table become one entry holding every row"}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Extract Table Node - Filters columns by prefix and removes prefix
export const ExtractTableNode: React.FC<{ data: ExtractTableNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [tablePrefix, setTablePrefix] = useState(data.tablePrefix || "");
  const [tablePrefixes, setTablePrefixes] = useState<string[]>(data.tablePrefixes || []);

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.tablePrefix !== undefined) setTablePrefix(data.tablePrefix);
    if (data.tablePrefixes !== undefined) setTablePrefixes(data.tablePrefixes);
  }, [data.tablePrefix, data.tablePrefixes]);

  // Auto-detect prefixes from connected table columns
  React.useEffect(() => {
    // Analyze the actual column names to detect table prefixes
    if (data.columnNames && data.columnNames.length > 0) {
      const prefixSet = new Set<string>();

      for (const columnName of data.columnNames) {
        // Look for pattern like "tablename_columnname"
        // Extract everything up to and including "_tables_"
        const match = columnName.match(/^(.+?_tables)_/);
        if (match) {
          prefixSet.add(match[1]);
        }
      }

      const detectedPrefixes = Array.from(prefixSet).sort();

      // Only update if the prefixes have changed
      if (JSON.stringify(detectedPrefixes) !== JSON.stringify(tablePrefixes)) {
        setTablePrefixes(detectedPrefixes);

        const updateEvent = {
          detail: { nodeId: id, tablePrefixes: detectedPrefixes },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [data.columnNames, id, tablePrefixes]);

  const handlePrefixChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setTablePrefix(newValue);
    const updateEvent = {
      detail: { nodeId: id, tablePrefix: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-blue-400 rounded-lg p-4 min-w-[250px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorExtractTableLabel || "Extract Table:"}
        </label>
        <select
          value={tablePrefix}
          onChange={handlePrefixChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-blue-400"
        >
          <option value="">{localized.nodeEditorSelectPrefix || "Select prefix..."}</option>
          {tablePrefixes.map((prefix) => (
            <option key={prefix} value={prefix}>
              {prefix}
            </option>
          ))}
        </select>
      </div>

      <div className="text-xs text-gray-300 italic my-2">
        {localized.nodeEditorExtractTableDescription || "Filters to columns with prefix and removes it"}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

// Aggregate Nested Node - Performs aggregations on nested arrays
export const AggregateNestedNode: React.FC<{ data: AggregateNestedNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [aggregateColumn, setAggregateColumn] = useState(data.aggregateColumn || "");
  const [aggregateType, setAggregateType] = useState<"min" | "max" | "sum" | "avg" | "count">(
    data.aggregateType || "min",
  );
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [filterColumn, setFilterColumn] = useState(data.filterColumn || "");
  const [filterOperator, setFilterOperator] = useState<
    "equals" | "notEquals" | "greaterThan" | "lessThan" | "greaterThanOrEqual" | "lessThanOrEqual"
  >(data.filterOperator || "equals");
  const [filterValue, setFilterValue] = useState(data.filterValue || "");

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.aggregateColumn !== undefined) setAggregateColumn(data.aggregateColumn);
    if (data.aggregateType !== undefined) setAggregateType(data.aggregateType);
  }, [data.aggregateColumn, data.aggregateType]);

  // Update column names when connected table changes
  React.useEffect(() => {
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
      return;
    }
    if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);

        const updateEvent = {
          detail: { nodeId: id, columnNames: fieldNames },
        };
        dispatchNodeDataUpdate(data, updateEvent.detail);
      }
    }
  }, [data.connectedTableName, data.columnNames, id]);

  const handleColumnChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setAggregateColumn(newValue);
    const updateEvent = {
      detail: { nodeId: id, aggregateColumn: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleTypeChange = (newType: "min" | "max" | "sum" | "avg" | "count") => {
    setAggregateType(newType);
    const updateEvent = {
      detail: { nodeId: id, aggregateType: newType },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleFilterColumnChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value;
    setFilterColumn(newValue);
    const updateEvent = {
      detail: { nodeId: id, filterColumn: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleFilterOperatorChange = (event: React.ChangeEvent<HTMLSelectElement>) => {
    const newValue = event.target.value as
      | "equals"
      | "notEquals"
      | "greaterThan"
      | "lessThan"
      | "greaterThanOrEqual"
      | "lessThanOrEqual";
    setFilterOperator(newValue);
    const updateEvent = {
      detail: { nodeId: id, filterOperator: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  const handleFilterValueChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setFilterValue(newValue);
    const updateEvent = {
      detail: { nodeId: id, filterValue: newValue },
    };
    dispatchNodeDataUpdate(data, updateEvent.detail);
  };

  return (
    <div className="bg-gray-700 border-2 border-orange-500 rounded-lg p-4 min-w-[250px] max-w-[300px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-cyan-500"
        data-input-type="NestedTableSelection"
      />

      <div className="text-white font-medium text-sm mb-2">{data.label}</div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorNestedTableSelection || "NestedTableSelection"}
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorAggregateColumnLabel || "Aggregate Column:"}
        </label>
        <select
          value={aggregateColumn}
          onChange={handleColumnChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-orange-400"
        >
          <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
          {columnNames.map((columnName) => (
            <option key={columnName} value={columnName}>
              {columnName}
            </option>
          ))}
        </select>
      </div>

      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorAggregationTypeLabel || "Aggregation Type:"}
        </label>
        <div className="space-y-1">
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={aggregateType === "min"}
              onChange={() => handleTypeChange("min")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorAggregationMinKeepRow || "MIN (Keep Row)"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={aggregateType === "max"}
              onChange={() => handleTypeChange("max")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorAggregationMaxKeepRow || "MAX (Keep Row)"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={aggregateType === "sum"}
              onChange={() => handleTypeChange("sum")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorAggregationSum || "SUM"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={aggregateType === "avg"}
              onChange={() => handleTypeChange("avg")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorAggregationAvg || "AVG"}</span>
          </label>
          <label className="flex items-center gap-2 cursor-pointer">
            <input
              type="radio"
              checked={aggregateType === "count"}
              onChange={() => handleTypeChange("count")}
              className="w-3 h-3"
            />
            <span className="text-xs text-white">{localized.nodeEditorAggregationCount || "COUNT"}</span>
          </label>
        </div>
      </div>

      <div className="mb-2 border-t border-gray-600 pt-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorFilterOptionalLabel || "Filter (Optional):"}
        </label>
        <select
          value={filterColumn}
          onChange={handleFilterColumnChange}
          className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-orange-400 mb-2"
        >
          <option value="">{localized.nodeEditorNoFilter || "No filter"}</option>
          {columnNames.map((columnName) => (
            <option key={columnName} value={columnName}>
              {columnName}
            </option>
          ))}
        </select>

        {filterColumn && (
          <>
            <select
              value={filterOperator}
              onChange={handleFilterOperatorChange}
              className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-orange-400 mb-2"
            >
              <option value="equals">=</option>
              <option value="notEquals">≠</option>
              <option value="greaterThan">&gt;</option>
              <option value="lessThan">&lt;</option>
              <option value="greaterThanOrEqual">≥</option>
              <option value="lessThanOrEqual">≤</option>
            </select>

            <input
              type="text"
              value={filterValue}
              onChange={handleFilterValueChange}
              placeholder={localized.nodeEditorFilterValue || "Filter value..."}
              className="w-full p-2 text-sm bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-orange-400"
            />
          </>
        )}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorNestedTableSelection || "NestedTableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="NestedTableSelection"
      />
    </div>
  );
};

type GroupByAggregationDraft = GroupByAggregation & { id: string };
type GroupByAggregationInput = GroupByAggregation & { id?: string };

export const GroupByNode: React.FC<{ data: GroupByNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [groupByColumns, setGroupByColumns] = useState<string[]>(data.groupByColumns || []);
  const incomingAggregations = data.aggregations as GroupByAggregationInput[] | undefined;
  const [aggregations, setAggregations] = useState<GroupByAggregationDraft[]>(
    incomingAggregations?.map((agg, idx) => ({
      ...agg,
      id: agg.id || `agg_${idx}`,
    })) || [],
  );
  // inputColumnNames: columns available from the connected node (for dropdowns)
  const [inputColumnNames, setInputColumnNames] = useState<string[]>([]);

  // Sync local state with prop changes (but prevent feedback loops)
  React.useEffect(() => {
    if (data.groupByColumns !== undefined && JSON.stringify(data.groupByColumns) !== JSON.stringify(groupByColumns)) {
      setGroupByColumns(data.groupByColumns);
    }
  }, [data.groupByColumns]);

  React.useEffect(() => {
    if (incomingAggregations !== undefined) {
      // Compare without IDs to prevent loops (we strip IDs when sending to parent)
      const currentWithoutIds = aggregations.map(({ id, ...rest }) => rest);
      const incomingWithoutIds = incomingAggregations.map(({ id, ...rest }) => rest);

      if (JSON.stringify(currentWithoutIds) !== JSON.stringify(incomingWithoutIds)) {
        setAggregations(
          incomingAggregations.map((agg, idx) => ({
            ...agg,
            id: agg.id || aggregations[idx]?.id || `agg_${idx}`,
          })),
        );
      }
    }
  }, [aggregations, incomingAggregations]);

  // Extract INPUT column names from connected node (not the calculated output columns)
  React.useEffect(() => {
    // Check if we have explicit inputColumnNames from the saved data or connection
    const dataInputColumns = data.inputColumnNames;
    if (dataInputColumns && dataInputColumns.length > 0) {
      // Only update if they're different from current state
      if (JSON.stringify(dataInputColumns) !== JSON.stringify(inputColumnNames)) {
        nodeEditorDebugLog(`[GroupBy ${id}] Setting inputColumnNames from data:`, dataInputColumns);
        setInputColumnNames(dataInputColumns);
      }
    }
    // Otherwise, if inputColumnNames is empty, try to extract from columnNames
    else if (inputColumnNames.length === 0 && data.columnNames && data.columnNames.length > 0) {
      // Filter out aggregation output columns (those starting with "agg_")
      // to get the actual input columns from the connected node
      const inputCols = data.columnNames.filter((col: string) => !col.startsWith("agg_"));

      if (inputCols.length > 0) {
        nodeEditorDebugLog(`[GroupBy ${id}] Extracting inputColumnNames from columnNames:`, inputCols);
        setInputColumnNames(inputCols);
      }
    }
  }, [data.columnNames, data.inputColumnNames, inputColumnNames, id]);

  // Sync groupByColumns to node data
  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, groupByColumns });
  }, [groupByColumns, id]);

  // Sync aggregations to node data
  React.useEffect(() => {
    const aggregationsWithoutId = aggregations.map(({ id, ...rest }) => rest);
    dispatchNodeDataUpdate(data, { nodeId: id, aggregations: aggregationsWithoutId });
  }, [aggregations, id]);

  // Sync inputColumnNames to node data whenever it changes (to persist when saved)
  React.useEffect(() => {
    if (inputColumnNames.length > 0 && JSON.stringify(inputColumnNames) !== JSON.stringify(data.inputColumnNames)) {
      nodeEditorDebugLog(`[GroupBy ${id}] Syncing inputColumnNames to node data:`, inputColumnNames);
      dispatchNodeDataUpdate(data, { nodeId: id, inputColumnNames });
    }
  }, [inputColumnNames, id]);

  // Calculate and propagate output column names based on groupByColumns and aggregations
  React.useEffect(() => {
    // Output columns = group by columns + aggregation output names
    const outputColumnNames = [...groupByColumns, ...aggregations.map((agg) => agg.outputName)];

    const outputChanged = JSON.stringify(outputColumnNames) !== JSON.stringify(data.columnNames);

    // Only update if output columns changed
    if (outputChanged) {
      dispatchNodeDataUpdate(data, { nodeId: id, columnNames: outputColumnNames });
    }
  }, [groupByColumns, aggregations, id, data.columnNames]);

  const toggleGroupByColumn = (columnName: string) => {
    setGroupByColumns((prev) =>
      prev.includes(columnName) ? prev.filter((c) => c !== columnName) : [...prev, columnName],
    );
  };

  const addAggregation = () => {
    const newAggregation = {
      id: `agg_${Date.now()}`,
      sourceColumn: inputColumnNames[0] || "",
      operation: "max" as const,
      outputName: `agg_${aggregations.length + 1}`,
    };
    setAggregations([...aggregations, newAggregation]);
  };

  const removeAggregation = (aggId: string) => {
    setAggregations(aggregations.filter((a) => a.id !== aggId));
  };

  const updateAggregation = (
    aggId: string,
    updates: Partial<{
      sourceColumn: string;
      operation: "max" | "min" | "sum" | "avg" | "count" | "first" | "last";
      outputName: string;
      defaultValue: string;
    }>,
  ) => {
    setAggregations(aggregations.map((a) => (a.id === aggId ? { ...a, ...updates } : a)));
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">{localized.nodeEditorGroupByTitle || "Group By"}</div>

      {/* Group By Columns Section */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorGroupByColumnsLabel || "Group By Columns:"}
        </label>
        <div
          className="max-h-32 overflow-y-auto bg-gray-800 border border-gray-600 rounded p-2 scrollable-node-content"
          onWheel={stopWheelPropagation}
        >
          {inputColumnNames.length === 0 ? (
            <div className="text-xs text-gray-500">
              {localized.nodeEditorNoColumnsAvailable || "No columns available"}
            </div>
          ) : (
            inputColumnNames.map((columnName) => (
              <label key={columnName} className="flex items-center gap-2 cursor-pointer mb-1">
                <input
                  type="checkbox"
                  checked={groupByColumns.includes(columnName)}
                  onChange={() => toggleGroupByColumn(columnName)}
                  className="w-3 h-3"
                />
                <span className="text-xs text-white">{columnName}</span>
              </label>
            ))
          )}
        </div>
        <div className="text-xs text-gray-400 mt-1">
          {localized.nodeEditorSelectedLabel || "Selected:"} {groupByColumns.length}
        </div>
      </div>

      {/* Aggregations Section */}
      <div className="mb-3">
        <div className="flex items-center justify-between mb-2">
          <label className="text-xs text-gray-300">{localized.nodeEditorAggregationsLabel || "Aggregations:"}</label>
          <button
            onClick={addAggregation}
            className="text-xs bg-purple-600 hover:bg-purple-700 text-white px-2 py-1 rounded"
          >
            + {localized.add || "Add"}
          </button>
        </div>

        <div className="space-y-2 max-h-64 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {aggregations.map((agg) => (
            <div key={agg.id} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center justify-between mb-2">
                <span className="text-xs text-gray-400">{localized.nodeEditorAggregationLabel || "Aggregation"}</span>
                <button onClick={() => removeAggregation(agg.id)} className="text-xs text-red-400 hover:text-red-300">
                  ✕
                </button>
              </div>

              <select
                value={agg.sourceColumn}
                onChange={(e) => updateAggregation(agg.id, { sourceColumn: e.target.value })}
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1"
              >
                <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
                {inputColumnNames.map((col) => (
                  <option key={col} value={col}>
                    {col}
                  </option>
                ))}
              </select>

              <select
                value={agg.operation}
                onChange={(e) =>
                  updateAggregation(agg.id, {
                    operation: e.target.value as "max" | "min" | "sum" | "avg" | "count" | "first" | "last",
                  })
                }
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1"
              >
                <option value="max">{localized.nodeEditorAggregationOpMax || "MAX"}</option>
                <option value="min">{localized.nodeEditorAggregationOpMin || "MIN"}</option>
                <option value="sum">{localized.nodeEditorAggregationOpSum || "SUM"}</option>
                <option value="avg">{localized.nodeEditorAggregationOpAvg || "AVG"}</option>
                <option value="count">{localized.nodeEditorAggregationOpCount || "COUNT"}</option>
                <option value="first">{localized.nodeEditorAggregationOpFirst || "FIRST"}</option>
                <option value="last">{localized.nodeEditorAggregationOpLast || "LAST"}</option>
              </select>

              <input
                type="text"
                value={agg.outputName}
                onChange={(e) => updateAggregation(agg.id, { outputName: e.target.value })}
                placeholder={localized.nodeEditorOutputColumnNamePlaceholder || "Output column name..."}
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1"
              />

              <input
                type="text"
                value={agg.defaultValue || ""}
                onChange={(e) => updateAggregation(agg.id, { defaultValue: e.target.value })}
                placeholder={
                  localized.nodeEditorDefaultValueIfNoRowsMatchPlaceholder || "Default value (if no rows match)..."
                }
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
              />
            </div>
          ))}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const DeduplicateNode: React.FC<{ data: DeduplicateNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [dedupeByColumns, setDedupeByColumns] = useState<string[]>(data.dedupeByColumns || []);
  const [dedupeAgainstVanilla, setDedupeAgainstVanilla] = useState<boolean>(data.dedupeAgainstVanilla || false);

  // inputColumnNames: columns available from the connected node (for dropdowns)
  const [inputColumnNames, setInputColumnNames] = useState<string[]>([]);

  // Sync local state with prop changes (but prevent feedback loops)
  React.useEffect(() => {
    if (
      data.dedupeByColumns !== undefined &&
      JSON.stringify(data.dedupeByColumns) !== JSON.stringify(dedupeByColumns)
    ) {
      setDedupeByColumns(data.dedupeByColumns);
    }
  }, [data.dedupeByColumns]);

  React.useEffect(() => {
    if (data.dedupeAgainstVanilla !== undefined && data.dedupeAgainstVanilla !== dedupeAgainstVanilla) {
      setDedupeAgainstVanilla(data.dedupeAgainstVanilla);
    }
  }, [data.dedupeAgainstVanilla]);

  // Extract INPUT column names from connected node (not the calculated output columns)
  React.useEffect(() => {
    // Check if we have explicit inputColumnNames from the saved data or connection
    const dataInputColumns = data.inputColumnNames;
    if (dataInputColumns && dataInputColumns.length > 0) {
      // Only update if they're different from current state
      if (JSON.stringify(dataInputColumns) !== JSON.stringify(inputColumnNames)) {
        nodeEditorDebugLog(`[DeduplicateNode ${id}] Setting inputColumnNames from data:`, dataInputColumns);
        setInputColumnNames(dataInputColumns);
      }
    }
    // Otherwise, if inputColumnNames is empty, try to extract from columnNames
    else if (inputColumnNames.length === 0 && data.columnNames && data.columnNames.length > 0) {
      // Filter out aggregation output columns (those starting with "agg_")
      // to get the actual input columns from the connected node
      const inputCols = data.columnNames.filter((col: string) => !col.startsWith("agg_"));

      if (inputCols.length > 0) {
        nodeEditorDebugLog(`[DeduplicateNode ${id}] Extracting inputColumnNames from columnNames:`, inputCols);
        setInputColumnNames(inputCols);
      }
    }
  }, [data.columnNames, data.inputColumnNames, inputColumnNames, id]);

  // Sync dedupeByColumns to node data
  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, dedupeByColumns });
  }, [dedupeByColumns, id]);

  // Sync dedupeAgainstVanilla to node data
  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, dedupeAgainstVanilla });
  }, [dedupeAgainstVanilla, id]);

  // Sync inputColumnNames to node data whenever it changes (to persist when saved)
  React.useEffect(() => {
    if (inputColumnNames.length > 0 && JSON.stringify(inputColumnNames) !== JSON.stringify(data.inputColumnNames)) {
      nodeEditorDebugLog(`[DeduplicateNode ${id}] Syncing inputColumnNames to node data:`, inputColumnNames);
      dispatchNodeDataUpdate(data, { nodeId: id, inputColumnNames });
    }
  }, [inputColumnNames, id]);

  // Propagate output column names - Deduplicate keeps ALL columns, just removes duplicate rows
  // Unlike GroupBy which reduces columns, Deduplicate passes through all input columns
  React.useEffect(() => {
    // Output columns = all input columns (deduplicate doesn't reduce columns)
    const outputColumnNames = [...inputColumnNames];

    const outputChanged =
      outputColumnNames.length > 0 && JSON.stringify(outputColumnNames) !== JSON.stringify(data.columnNames);

    // Only update if output columns changed and we have input columns
    if (outputChanged) {
      dispatchNodeDataUpdate(data, { nodeId: id, columnNames: outputColumnNames });
    }
  }, [inputColumnNames, id, data.columnNames]);

  const toggleDedupeByColumn = (columnName: string) => {
    setDedupeByColumns((prev) =>
      prev.includes(columnName) ? prev.filter((c) => c !== columnName) : [...prev, columnName],
    );
  };

  const handleDedupeAgainstVanillaChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    setDedupeAgainstVanilla(event.target.checked);
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">
        {localized.nodeEditorDeduplicateByTitle || "Deduplicate By"}
      </div>

      {/* Group By Columns Section */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorDeduplicateByColumnsLabel || "Deduplicate By Columns:"}
        </label>
        <div
          className="max-h-32 overflow-y-auto bg-gray-800 border border-gray-600 rounded p-2 scrollable-node-content"
          onWheel={stopWheelPropagation}
        >
          {inputColumnNames.length === 0 ? (
            <div className="text-xs text-gray-500">
              {localized.nodeEditorNoColumnsAvailable || "No columns available"}
            </div>
          ) : (
            inputColumnNames.map((columnName) => (
              <label key={columnName} className="flex items-center gap-2 cursor-pointer mb-1">
                <input
                  type="checkbox"
                  checked={dedupeByColumns.includes(columnName)}
                  onChange={() => toggleDedupeByColumn(columnName)}
                  className="w-3 h-3"
                />
                <span className="text-xs text-white">{columnName}</span>
              </label>
            ))
          )}
        </div>
        <div className="text-xs text-gray-400 mt-1">
          {localized.nodeEditorSelectedLabel || "Selected:"} {dedupeByColumns.length}
        </div>
      </div>

      {/* Against Vanilla Data Checkbox */}
      <div className="mb-3">
        <label className="flex items-center text-xs text-gray-300 cursor-pointer">
          <input
            type="checkbox"
            checked={dedupeAgainstVanilla}
            onChange={handleDedupeAgainstVanillaChange}
            className="mr-2 w-4 h-4 rounded border-gray-600 bg-gray-800 text-purple-500 focus:ring-purple-400"
          />
          {localized.nodeEditorAgainstVanillaData || "Against vanilla data"}
        </label>
        <div className="text-xs text-gray-500 mt-1 ml-6">
          {localized.nodeEditorRemoveRowsThatExistInVanilla || "Remove rows that exist in vanilla, keep modded rows"}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">{localized.nodeEditorOutput || "Output:"} TableSelection</div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const GenerateRowsNode: React.FC<{ data: GenerateRowsNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [transformations, setTransformations] = useState<ColumnTransformation[]>(data.transformations || []);
  const [outputTables, setOutputTables] = useState<OutputTableConfig[]>(data.outputTables || []);
  const [outputCount, setOutputCount] = useState<number>(data.outputCount || 2);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);
  const [tableNames, setTableNames] = useState<string[]>([]);
  const [customSchemaColumns, setCustomSchemaColumns] = useState<string[]>(data.customSchemaColumns || []);

  // Sync local state with prop changes
  React.useEffect(() => {
    nodeEditorDebugLog(`[GenerateRows ${id}] Syncing props to state:`, {
      propsTransformations: data.transformations?.length,
      propsOutputTables: data.outputTables?.length,
    });
    if (data.transformations !== undefined) setTransformations(data.transformations);
    if (data.outputTables !== undefined) setOutputTables(data.outputTables);
    if (data.outputCount !== undefined) setOutputCount(data.outputCount);
  }, [data.transformations, data.outputTables, data.outputCount, id]);

  // Sync custom schema columns from connected CustomSchema node
  React.useEffect(() => {
    if (data.customSchemaColumns) {
      setCustomSchemaColumns(data.customSchemaColumns);
    }
  }, [data.customSchemaColumns]);

  // Note: columnMapping is no longer used - transformations are automatically included
  // based on their targetTableHandleId. Keeping the field for backward compatibility.

  // Extract column names from connected input
  React.useEffect(() => {
    // Prefer inputColumnNames (from connection) over everything else
    // This ensures we get the actual columns from the connected source,
    // including new columns from addnewcolumn, transformations, etc.
    if (data.inputColumnNames && data.inputColumnNames.length > 0) {
      setColumnNames(data.inputColumnNames);
    } else if (data.columnNames && data.columnNames.length > 0) {
      // Use columnNames from data if already provided (from connection propagation)
      setColumnNames(data.columnNames);
    } else if (data.connectedTableName && data.DBNameToDBVersions) {
      // Otherwise fall back to looking up schema from DBNameToDBVersions
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);
      }
    }

    // Extract all available table names from DBNameToDBVersions
    if (data.DBNameToDBVersions) {
      const names = Object.keys(data.DBNameToDBVersions);
      setTableNames(names);
    }
  }, [data.inputColumnNames, data.columnNames, data.connectedTableName, data.DBNameToDBVersions]);

  // Sync transformations to node data
  React.useEffect(() => {
    nodeEditorDebugLog(`[GenerateRows ${id}] Syncing transformations to node.data:`, transformations.length);
    dispatchNodeDataUpdate(data, { nodeId: id, transformations });
  }, [transformations, id]);

  // Sync outputTables to node data
  React.useEffect(() => {
    nodeEditorDebugLog(`[GenerateRows ${id}] Syncing outputTables to node.data:`, outputTables.length);
    dispatchNodeDataUpdate(data, { nodeId: id, outputTables, outputCount });
  }, [outputTables, outputCount, id]);

  const addTransformation = () => {
    const newTransformation: ColumnTransformation = {
      id: `trans_${Date.now()}`,
      sourceColumn: columnNames[0] || "",
      transformationType: "none",
      outputColumnName: `output_${transformations.length + 1}`,
      targetTableHandleId: outputTables[0]?.handleId || "",
    };
    setTransformations([...transformations, newTransformation]);
  };

  const removeTransformation = (transId: string) => {
    setTransformations(transformations.filter((t) => t.id !== transId));
  };

  const moveTransformationUp = (transId: string) => {
    const index = transformations.findIndex((t) => t.id === transId);
    if (index <= 0) return; // Already at top or not found

    const newTransformations = [...transformations];
    [newTransformations[index - 1], newTransformations[index]] = [
      newTransformations[index],
      newTransformations[index - 1],
    ];
    setTransformations(newTransformations);
  };

  const moveTransformationDown = (transId: string) => {
    const index = transformations.findIndex((t) => t.id === transId);
    if (index < 0 || index >= transformations.length - 1) return; // Already at bottom or not found

    const newTransformations = [...transformations];
    [newTransformations[index], newTransformations[index + 1]] = [
      newTransformations[index + 1],
      newTransformations[index],
    ];
    setTransformations(newTransformations);
  };

  const updateTransformation = (transId: string, updates: Partial<ColumnTransformation>) => {
    setTransformations(transformations.map((t) => (t.id === transId ? { ...t, ...updates } : t)));
  };

  const updateOutputCount = (count: number) => {
    setOutputCount(count);

    // Adjust outputTables array to match count
    const newOutputTables = [...outputTables];
    while (newOutputTables.length < count) {
      newOutputTables.push({
        handleId: `output-table${newOutputTables.length + 1}`,
        name: `Table ${newOutputTables.length + 1}`,
        existingTableName: tableNames[0] || "",
        columnMapping: [],
      });
    }
    while (newOutputTables.length > count) {
      newOutputTables.pop();
    }
    setOutputTables(newOutputTables);
  };

  const updateOutputTable = (index: number, updates: Partial<OutputTableConfig>) => {
    const newOutputTables = [...outputTables];
    newOutputTables[index] = { ...newOutputTables[index], ...updates };
    setOutputTables(newOutputTables);
  };

  // Note: toggleColumnInMapping removed - columnMapping is no longer used
  // Transformations are automatically included based on targetTableHandleId

  const updateStaticValue = (outputIndex: number, columnName: string, value: string) => {
    const currentStaticValues = outputTables[outputIndex]?.staticValues || {};
    const newStaticValues = { ...currentStaticValues, [columnName]: value };
    updateOutputTable(outputIndex, { staticValues: newStaticValues });
  };

  const getAvailableStaticColumns = (outputIndex: number): string[] => {
    const output = outputTables[outputIndex];
    if (!output?.existingTableName) return [];

    // Handle custom schema case
    if (output.existingTableName === "__custom_schema__") {
      // Get transformed column names for this table
      const transformedColumns = new Set(
        transformations
          .filter((trans) => trans.targetTableHandleId === output.handleId)
          .map((trans) => trans.outputColumnName),
      );

      // Return custom schema columns that are NOT transformed
      return customSchemaColumns.filter((col: string) => !transformedColumns.has(col));
    }

    if (!data.DBNameToDBVersions) return [];

    const versions = data.DBNameToDBVersions[output.existingTableName];
    if (!versions || versions.length === 0) return [];

    const schema =
      (output.tableVersion !== undefined ? versions.find((v) => v.version === output.tableVersion) : undefined) ??
      getTableVersion(output.existingTableName, versions, defaultTableVersions) ??
      versions[0];
    const allColumns = schema.fields.map((field) => field.name);

    // Get transformed column names for this table
    const transformedColumns = new Set(
      transformations
        .filter((trans) => trans.targetTableHandleId === output.handleId)
        .map((trans) => trans.outputColumnName),
    );

    // Return columns that are NOT transformed (remaining columns need static values)
    return allColumns.filter((col: string) => !transformedColumns.has(col));
  };

  return (
    <div className="bg-gray-700 border-2 border-green-600 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      {/* Main TableSelection input */}
      <Handle
        type="target"
        position={Position.Left}
        id="input-table"
        className="w-3 h-3 bg-orange-500"
        style={{ top: "50%" }}
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">
        {localized.nodeEditorGenerateRowsTitle || "Generate Rows"}
      </div>

      {/* Transformations Section */}
      <div className="mb-3">
        <div className="flex items-center justify-between mb-2">
          <label className="text-xs text-gray-300">
            {localized.nodeEditorTransformationsLabel || "Transformations:"}
          </label>
          <button
            onClick={addTransformation}
            className="text-xs bg-green-600 hover:bg-green-700 text-white px-2 py-1 rounded"
          >
            + {localized.add || "Add"}
          </button>
        </div>

        <div className="space-y-2 max-h-60 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {transformations.map((trans, transIndex) => {
            // Build available source columns for this transformation
            // Include original columns + output columns from previous transformations
            const availableSourceColumns = [
              ...columnNames,
              ...transformations
                .slice(0, transIndex)
                .map((t) => t.outputColumnName)
                .filter((name) => name && name.trim() !== ""),
            ];

            return (
              <div key={trans.id} className="bg-gray-800 p-2 rounded border border-gray-600">
                <div className="flex items-center justify-between mb-1">
                  <span className="text-xs text-gray-400">→ {trans.outputColumnName}</span>
                  <div className="flex items-center gap-1">
                    <button
                      onClick={() => moveTransformationUp(trans.id)}
                      disabled={transIndex === 0}
                      className={`text-xs ${
                        transIndex === 0 ? "text-gray-600 cursor-not-allowed" : "text-blue-400 hover:text-blue-300"
                      }`}
                      title={localized.nodeEditorMoveUp || "Move up"}
                    >
                      ▲
                    </button>
                    <button
                      onClick={() => moveTransformationDown(trans.id)}
                      disabled={transIndex === transformations.length - 1}
                      className={`text-xs ${
                        transIndex === transformations.length - 1
                          ? "text-gray-600 cursor-not-allowed"
                          : "text-blue-400 hover:text-blue-300"
                      }`}
                      title={localized.nodeEditorMoveDown || "Move down"}
                    >
                      ▼
                    </button>
                    <button
                      onClick={() => removeTransformation(trans.id)}
                      className="text-xs text-red-400 hover:text-red-300"
                      title={localized.remove || "Remove"}
                    >
                      ✕
                    </button>
                  </div>
                </div>

                <select
                  value={trans.sourceColumn}
                  onChange={(e) => updateTransformation(trans.id, { sourceColumn: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                >
                  <option value="">{localized.nodeEditorSelectSourceColumn || "Select source column..."}</option>
                  {columnNames.map((col) => (
                    <option key={col} value={col}>
                      {col}
                    </option>
                  ))}
                  {transformations
                    .slice(0, transIndex)
                    .filter((t) => t.outputColumnName && t.outputColumnName.trim() !== "")
                    .map((t) => (
                      <option key={t.outputColumnName} value={t.outputColumnName}>
                        {t.outputColumnName} ({localized.nodeEditorFromTransformation || "from transformation"})
                      </option>
                    ))}
                </select>

                <select
                  value={trans.transformationType}
                  onChange={(e) =>
                    updateTransformation(trans.id, {
                      transformationType: e.target.value as
                        | "none"
                        | "prefix"
                        | "suffix"
                        | "add"
                        | "subtract"
                        | "multiply"
                        | "divide"
                        | "counter"
                        | "counter_range"
                        | "filterequal"
                        | "filternotequal",
                    })
                  }
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                >
                  <option value="none">
                    {localized.nodeEditorTransformationNonePassThrough || "None (pass through)"}
                  </option>
                  <option value="prefix">{localized.nodeEditorTransformationAddPrefix || "Add Prefix"}</option>
                  <option value="suffix">{localized.nodeEditorTransformationAddSuffix || "Add Suffix"}</option>
                  <option value="add">{localized.nodeEditorTransformationAddNumber || "Add Number (+)"}</option>
                  <option value="subtract">
                    {localized.nodeEditorTransformationSubtractNumber || "Subtract Number (-)"}
                  </option>
                  <option value="multiply">{localized.nodeEditorTransformationMultiply || "Multiply (*)"}</option>
                  <option value="divide">{localized.nodeEditorTransformationDivide || "Divide (/)"}</option>
                  <option value="counter">
                    {localized.nodeEditorTransformationCounterUniqueSequential || "Counter (unique sequential)"}
                  </option>
                  <option value="counter_range">
                    {localized.nodeEditorTransformationCounterCustomRange || "Counter (custom range)"}
                  </option>
                  <option value="filterequal">
                    {localized.nodeEditorTransformationFilterRowsEqual || "Filter Rows: Equal (skip if equal)"}
                  </option>
                  <option value="filternotequal">
                    {localized.nodeEditorTransformationFilterRowsNotEqual ||
                      "Filter Rows: Not Equal (skip if not equal)"}
                  </option>
                </select>

                {trans.transformationType === "prefix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorPrefixPlaceholder || "Prefix..."}
                    value={trans.prefix || ""}
                    onChange={(e) => updateTransformation(trans.id, { prefix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "suffix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorSuffixPlaceholder || "Suffix..."}
                    value={trans.suffix || ""}
                    onChange={(e) => updateTransformation(trans.id, { suffix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {(trans.transformationType === "add" ||
                  trans.transformationType === "subtract" ||
                  trans.transformationType === "multiply" ||
                  trans.transformationType === "divide") && (
                  <input
                    type="number"
                    placeholder={localized.nodeEditorNumberValuePlaceholder || "Number value..."}
                    value={trans.numericValue ?? ""}
                    onChange={(e) => updateTransformation(trans.id, { numericValue: parseFloat(e.target.value) || 0 })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "counter" && (
                  <input
                    type="number"
                    placeholder={
                      localized.nodeEditorStartNumberDefault10000Placeholder || "Start number (default: 10000)..."
                    }
                    value={trans.startNumber ?? ""}
                    onChange={(e) =>
                      updateTransformation(trans.id, { startNumber: parseInt(e.target.value) || undefined })
                    }
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "counter_range" && (
                  <div className="space-y-1">
                    <input
                      type="text"
                      placeholder={localized.nodeEditorRangeStartPlaceholder || "Start (e.g., 1 or {{startOption}})"}
                      value={trans.rangeStart ?? ""}
                      onChange={(e) => updateTransformation(trans.id, { rangeStart: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <input
                      type="text"
                      placeholder={localized.nodeEditorRangeEndPlaceholder || "End (e.g., 10 or {{endOption}})"}
                      value={trans.endNumber ?? ""}
                      onChange={(e) => updateTransformation(trans.id, { endNumber: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <input
                      type="text"
                      placeholder={
                        localized.nodeEditorRangeIncrementPlaceholder || "Increment (e.g., 1 or {{incOption}})"
                      }
                      value={trans.rangeIncrement ?? "1"}
                      onChange={(e) => updateTransformation(trans.id, { rangeIncrement: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <div className="text-xs text-gray-500">
                      {localized.nodeEditorGeneratesRowsFromStartToEnd || "Generates rows from start to end"}
                    </div>
                  </div>
                )}

                {(trans.transformationType === "filterequal" || trans.transformationType === "filternotequal") && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorFilterValue || "Filter value..."}
                    value={trans.filterValue || ""}
                    onChange={(e) => updateTransformation(trans.id, { filterValue: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                <input
                  type="text"
                  placeholder={localized.nodeEditorOutputColumnNamePlaceholder || "Output column name..."}
                  value={trans.outputColumnName}
                  onChange={(e) => updateTransformation(trans.id, { outputColumnName: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                />

                <select
                  value={trans.targetTableHandleId}
                  onChange={(e) => updateTransformation(trans.id, { targetTableHandleId: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                >
                  <option value="">{localized.nodeEditorSelectTargetTable || "Select target table..."}</option>
                  {outputTables.map((table) => (
                    <option key={table.handleId} value={table.handleId}>
                      {table.name || table.handleId}
                    </option>
                  ))}
                </select>
              </div>
            );
          })}

          {transformations.length === 0 && (
            <div className="text-xs text-gray-500 text-center py-2">
              {localized.nodeEditorNoTransformationsYet || "No transformations yet"}
            </div>
          )}
        </div>
      </div>

      {/* Output Count */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorNumberOfOutputsLabel || "Number of Outputs:"}
        </label>
        <div className="flex gap-2">
          {[1, 2, 3, 4].map((num) => (
            <label key={num} className="flex items-center gap-1 cursor-pointer">
              <input
                type="radio"
                checked={outputCount === num}
                onChange={() => updateOutputCount(num)}
                className="w-3 h-3"
              />
              <span className="text-xs text-white">{num}</span>
            </label>
          ))}
        </div>
      </div>

      {/* Output Tables Configuration */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-2">
          {localized.nodeEditorOutputTablesLabel || "Output Tables:"}
        </label>
        <div className="space-y-2 max-h-48 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {outputTables.map((output, idx) => (
            <div key={output.handleId} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="text-xs text-gray-400 mb-1">
                {localized.nodeEditorOutputItem || "Output"} {idx + 1}
              </div>

              <select
                value={output.existingTableName}
                onChange={(e) => updateOutputTable(idx, { existingTableName: e.target.value, tableVersion: undefined })}
                className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
              >
                <option value="">{localized.nodeEditorSelectTableSchema || "Select table schema..."}</option>
                {customSchemaColumns.length > 0 && (
                  <option value="__custom_schema__" className="text-purple-400">
                    {localized.nodeEditorCustomSchemaConnected || "Custom Schema (connected)"}
                  </option>
                )}
                {tableNames.map((tableName) => (
                  <option key={tableName} value={tableName}>
                    {tableName}
                  </option>
                ))}
              </select>

              {(() => {
                const versions =
                  output.existingTableName && data.DBNameToDBVersions
                    ? data.DBNameToDBVersions[output.existingTableName]
                    : undefined;
                if (!versions || versions.length <= 1) return null;
                const activeVersion =
                  output.tableVersion !== undefined
                    ? output.tableVersion
                    : (getTableVersion(output.existingTableName, versions, defaultTableVersions)?.version ??
                      versions[0].version);
                return (
                  <select
                    value={activeVersion}
                    onChange={(e) => updateOutputTable(idx, { tableVersion: Number(e.target.value) })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  >
                    {versions.map((v) => (
                      <option key={v.version} value={v.version}>
                        {localized.version || "Version"} {v.version} ({v.fields?.length ?? 0}{" "}
                        {localized.columns || "Columns"})
                      </option>
                    ))}
                  </select>
                );
              })()}

              <div className="text-xs text-gray-400 mb-1">
                {localized.nodeEditorTransformedColumnsLabel || "Transformed Columns:"}
              </div>
              <div
                className="max-h-24 overflow-y-auto bg-gray-700 border border-gray-600 rounded p-1 mb-2 scrollable-node-content"
                onWheel={stopWheelPropagation}
              >
                {transformations
                  .filter((trans) => trans.targetTableHandleId === output.handleId)
                  .map((trans) => (
                    <div key={trans.id} className="flex items-center gap-2 p-1">
                      <span className="text-xs text-green-400">✓</span>
                      <span className="text-xs text-white">{trans.outputColumnName}</span>
                    </div>
                  ))}
                {transformations.filter((trans) => trans.targetTableHandleId === output.handleId).length === 0 && (
                  <div className="text-xs text-gray-500 text-center py-1">
                    {localized.nodeEditorNoTransformationsForThisTable || "No transformations for this table"}
                  </div>
                )}
              </div>

              <div className="text-xs text-gray-400 mb-1">
                {localized.nodeEditorStaticValuesRemainingColumnsLabel || "Static Values (remaining columns):"}
              </div>
              <div
                className="max-h-32 overflow-y-auto bg-gray-700 border border-gray-600 rounded p-1 scrollable-node-content"
                onWheel={stopWheelPropagation}
              >
                {getAvailableStaticColumns(idx).map((col) => (
                  <div key={col} className="flex items-center gap-1 mb-1">
                    <span className="text-xs text-white w-24 truncate" title={col}>
                      {col}:
                    </span>
                    <input
                      type="text"
                      placeholder={localized.nodeEditorValuePlaceholder || "value"}
                      value={output.staticValues?.[col] || ""}
                      onChange={(e) => updateStaticValue(idx, col, e.target.value)}
                      className="flex-1 bg-gray-600 border border-gray-500 text-white text-xs rounded px-1 py-0.5"
                    />
                  </div>
                ))}
                {getAvailableStaticColumns(idx).length === 0 && (
                  <div className="text-xs text-gray-500 text-center py-1">
                    {localized.nodeEditorAllColumnsMapped || "All columns mapped"}
                  </div>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutputsLabel || "Outputs:"} {outputCount}{" "}
        {localized.nodeEditorTableSelections || "TableSelections"}
      </div>

      {/* Output Handles */}
      {outputTables.map((output, idx) => (
        <Handle
          key={output.handleId}
          type="source"
          position={Position.Right}
          id={output.handleId}
          className="w-3 h-3 bg-green-500"
          data-output-type="TableSelection"
          style={{
            top: `${30 + (idx * 60) / (outputCount - 1 || 1)}%`,
            position: "absolute",
            right: -6,
          }}
        />
      ))}
    </div>
  );
};

// Schema-only variant of GenerateRows - accepts only CustomSchema input
export const GenerateRowsSchemaNode: React.FC<{ data: GenerateRowsNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [transformations, setTransformations] = useState<ColumnTransformation[]>(data.transformations || []);
  const [outputTables, setOutputTables] = useState<OutputTableConfig[]>(data.outputTables || []);
  const [outputCount, setOutputCount] = useState<number>(data.outputCount || 1);
  const [customSchemaColumns, setCustomSchemaColumns] = useState<string[]>(data.customSchemaColumns || []);

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.transformations !== undefined) setTransformations(data.transformations);
    if (data.outputTables !== undefined) setOutputTables(data.outputTables);
    if (data.outputCount !== undefined) setOutputCount(data.outputCount);
  }, [data.transformations, data.outputTables, data.outputCount]);

  // Sync custom schema columns from connected CustomSchema node
  React.useEffect(() => {
    if (data.customSchemaColumns) {
      setCustomSchemaColumns(data.customSchemaColumns);
    }
  }, [data.customSchemaColumns]);

  // Sync transformations to node data
  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, transformations });
  }, [transformations, id]);

  // Sync outputTables to node data
  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, outputTables, outputCount });
  }, [outputTables, outputCount, id]);

  const addTransformation = () => {
    const newTransformation: ColumnTransformation = {
      id: `trans_${Date.now()}`,
      sourceColumn: "",
      transformationType: "counter_range",
      outputColumnName: customSchemaColumns[0] || `output_${transformations.length + 1}`,
      targetTableHandleId: outputTables[0]?.handleId || "",
      rangeStart: "0",
      endNumber: "10",
      rangeIncrement: "1",
    };
    setTransformations([...transformations, newTransformation]);
  };

  const removeTransformation = (transId: string) => {
    setTransformations(transformations.filter((t) => t.id !== transId));
  };

  const updateTransformation = (transId: string, updates: Partial<ColumnTransformation>) => {
    setTransformations(transformations.map((t) => (t.id === transId ? { ...t, ...updates } : t)));
  };

  const updateOutputCount = (count: number) => {
    setOutputCount(count);

    const newOutputTables = [...outputTables];
    while (newOutputTables.length < count) {
      newOutputTables.push({
        handleId: `output-table${newOutputTables.length + 1}`,
        name: `Table ${newOutputTables.length + 1}`,
        existingTableName: "__custom_schema__",
        columnMapping: [],
      });
    }
    while (newOutputTables.length > count) {
      newOutputTables.pop();
    }
    setOutputTables(newOutputTables);
  };

  const updateOutputTable = (index: number, updates: Partial<OutputTableConfig>) => {
    const newOutputTables = [...outputTables];
    newOutputTables[index] = { ...newOutputTables[index], ...updates };
    setOutputTables(newOutputTables);
  };

  const updateStaticValue = (outputIndex: number, columnName: string, value: string) => {
    const currentStaticValues = outputTables[outputIndex]?.staticValues || {};
    const newStaticValues = { ...currentStaticValues, [columnName]: value };
    updateOutputTable(outputIndex, { staticValues: newStaticValues });
  };

  const getAvailableStaticColumns = (outputIndex: number): string[] => {
    const output = outputTables[outputIndex];
    if (!output) return [];

    // Get transformed column names for this table
    const transformedColumns = new Set(
      transformations
        .filter((trans) => trans.targetTableHandleId === output.handleId)
        .map((trans) => trans.outputColumnName),
    );

    // Return custom schema columns that are NOT transformed
    return customSchemaColumns.filter((col: string) => !transformedColumns.has(col));
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-600 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      {/* Custom Schema input only */}
      <Handle
        type="target"
        position={Position.Left}
        id="input-schema"
        className="w-3 h-3 bg-purple-500"
        style={{ top: "50%" }}
        data-input-type="CustomSchema"
      />

      <div className="text-sm font-bold text-white mb-3">
        {localized.nodeEditorGenerateRowsSchemaTitle || "Generate Rows (Schema)"}
      </div>
      <div className="text-xs text-gray-400 mb-2">
        <span className="text-purple-400">●</span>{" "}
        {localized.nodeEditorRequiresCustomSchemaInput || "Requires Custom Schema input"}
      </div>

      {customSchemaColumns.length === 0 && (
        <div className="text-xs text-yellow-400 mb-2 p-2 bg-yellow-900/30 rounded">
          {localized.nodeEditorConnectCustomSchemaToDefineColumns || "Connect a Custom Schema node to define columns"}
        </div>
      )}

      {/* Transformations Section */}
      <div className="mb-3">
        <div className="flex items-center justify-between mb-2">
          <label className="text-xs text-gray-300">
            {localized.nodeEditorTransformationsLabel || "Transformations:"}
          </label>
          <button
            onClick={addTransformation}
            className="text-xs bg-purple-600 hover:bg-purple-700 text-white px-2 py-1 rounded"
          >
            + {localized.add || "Add"}
          </button>
        </div>

        <div className="space-y-2 max-h-60 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {transformations.map((trans, transIndex) => {
            // Build available source columns (from previous transformations)
            const availableSourceColumns = transformations
              .slice(0, transIndex)
              .map((t) => t.outputColumnName)
              .filter((name) => name && name.trim() !== "");

            return (
              <div key={trans.id} className="bg-gray-800 p-2 rounded border border-gray-600">
                <div className="flex items-center justify-between mb-1">
                  <span className="text-xs text-gray-400">→ {trans.outputColumnName}</span>
                  <button
                    onClick={() => removeTransformation(trans.id)}
                    className="text-xs text-red-400 hover:text-red-300"
                    title={localized.remove || "Remove"}
                  >
                    ✕
                  </button>
                </div>

                <select
                  value={trans.transformationType}
                  onChange={(e) =>
                    updateTransformation(trans.id, {
                      transformationType: e.target.value as ColumnTransformation["transformationType"],
                    })
                  }
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                >
                  <option value="counter_range">
                    {localized.nodeEditorTransformationCounterCustomRange || "Counter (custom range)"}
                  </option>
                  <option value="none">{localized.nodeEditorTransformationNoneUseSource || "None (use source)"}</option>
                  <option value="prefix">{localized.nodeEditorTransformationAddPrefix || "Add Prefix"}</option>
                  <option value="suffix">{localized.nodeEditorTransformationAddSuffix || "Add Suffix"}</option>
                  <option value="add">{localized.nodeEditorTransformationAddNumber || "Add Number (+)"}</option>
                  <option value="subtract">
                    {localized.nodeEditorTransformationSubtractNumber || "Subtract Number (-)"}
                  </option>
                  <option value="multiply">{localized.nodeEditorTransformationMultiply || "Multiply (*)"}</option>
                  <option value="divide">{localized.nodeEditorTransformationDivide || "Divide (/)"}</option>
                </select>

                {trans.transformationType !== "counter_range" && (
                  <select
                    value={trans.sourceColumn}
                    onChange={(e) => updateTransformation(trans.id, { sourceColumn: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  >
                    <option value="">{localized.nodeEditorSelectSource || "Select source..."}</option>
                    {availableSourceColumns.map((col) => (
                      <option key={col} value={col}>
                        {col} ({localized.nodeEditorFromTransformation || "from transformation"})
                      </option>
                    ))}
                  </select>
                )}

                {trans.transformationType === "prefix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorPrefixPlaceholder || "Prefix..."}
                    value={trans.prefix || ""}
                    onChange={(e) => updateTransformation(trans.id, { prefix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "suffix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorSuffixPlaceholder || "Suffix..."}
                    value={trans.suffix || ""}
                    onChange={(e) => updateTransformation(trans.id, { suffix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {(trans.transformationType === "add" ||
                  trans.transformationType === "subtract" ||
                  trans.transformationType === "multiply" ||
                  trans.transformationType === "divide") && (
                  <input
                    type="number"
                    placeholder={localized.nodeEditorNumberValuePlaceholder || "Number value..."}
                    value={trans.numericValue ?? ""}
                    onChange={(e) => updateTransformation(trans.id, { numericValue: parseFloat(e.target.value) || 0 })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "counter_range" && (
                  <div className="space-y-1">
                    <input
                      type="text"
                      placeholder={localized.nodeEditorRangeStartPlaceholder || "Start (e.g., 1 or {{startOption}})"}
                      value={trans.rangeStart ?? ""}
                      onChange={(e) => updateTransformation(trans.id, { rangeStart: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <input
                      type="text"
                      placeholder={localized.nodeEditorRangeEndPlaceholder || "End (e.g., 10 or {{endOption}})"}
                      value={trans.endNumber ?? ""}
                      onChange={(e) => updateTransformation(trans.id, { endNumber: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <input
                      type="text"
                      placeholder={
                        localized.nodeEditorRangeIncrementPlaceholder || "Increment (e.g., 1 or {{incOption}})"
                      }
                      value={trans.rangeIncrement ?? "1"}
                      onChange={(e) => updateTransformation(trans.id, { rangeIncrement: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    />
                    <div className="text-xs text-gray-500">
                      {localized.nodeEditorGeneratesRowsFromStartToEnd || "Generates rows from start to end"}
                    </div>
                  </div>
                )}

                <input
                  type="text"
                  placeholder={localized.nodeEditorOutputColumnNamePlaceholder || "Output column name..."}
                  value={trans.outputColumnName}
                  onChange={(e) => updateTransformation(trans.id, { outputColumnName: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                />

                <select
                  value={trans.targetTableHandleId}
                  onChange={(e) => updateTransformation(trans.id, { targetTableHandleId: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                >
                  <option value="">{localized.nodeEditorSelectTargetTable || "Select target table..."}</option>
                  {outputTables.map((table) => (
                    <option key={table.handleId} value={table.handleId}>
                      {table.name || table.handleId}
                    </option>
                  ))}
                </select>
              </div>
            );
          })}

          {transformations.length === 0 && (
            <div className="text-xs text-gray-500 text-center py-2">
              {localized.nodeEditorNoTransformationsYet || "No transformations yet"}
            </div>
          )}
        </div>
      </div>

      {/* Output Count */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorNumberOfOutputsLabel || "Number of Outputs:"}
        </label>
        <div className="flex gap-2">
          {[1, 2, 3, 4].map((num) => (
            <label key={num} className="flex items-center gap-1 cursor-pointer">
              <input
                type="radio"
                checked={outputCount === num}
                onChange={() => updateOutputCount(num)}
                className="w-3 h-3"
              />
              <span className="text-xs text-white">{num}</span>
            </label>
          ))}
        </div>
      </div>

      {/* Output Tables Configuration */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-2">
          {localized.nodeEditorOutputTablesLabel || "Output Tables:"}
        </label>
        <div className="space-y-2 max-h-48 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {outputTables.map((output, idx) => (
            <div key={output.handleId} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="text-xs text-purple-400 mb-1">
                {localized.nodeEditorOutputItem || "Output"} {idx + 1} (
                {localized.nodeEditorCustomSchema || "Custom Schema"})
              </div>

              <div className="text-xs text-gray-400 mb-1">
                {localized.nodeEditorTransformedColumnsLabel || "Transformed Columns:"}
              </div>
              <div
                className="max-h-24 overflow-y-auto bg-gray-700 border border-gray-600 rounded p-1 mb-2 scrollable-node-content"
                onWheel={stopWheelPropagation}
              >
                {transformations
                  .filter((trans) => trans.targetTableHandleId === output.handleId)
                  .map((trans) => (
                    <div key={trans.id} className="flex items-center gap-2 p-1">
                      <span className="text-xs text-green-400">✓</span>
                      <span className="text-xs text-white">{trans.outputColumnName}</span>
                    </div>
                  ))}
                {transformations.filter((trans) => trans.targetTableHandleId === output.handleId).length === 0 && (
                  <div className="text-xs text-gray-500 text-center py-1">
                    {localized.nodeEditorNoTransformationsForThisTable || "No transformations for this table"}
                  </div>
                )}
              </div>

              <div className="text-xs text-gray-400 mb-1">
                {localized.nodeEditorStaticValuesRemainingColumnsLabel || "Static Values (remaining columns):"}
              </div>
              <div
                className="max-h-32 overflow-y-auto bg-gray-700 border border-gray-600 rounded p-1 scrollable-node-content"
                onWheel={stopWheelPropagation}
              >
                {getAvailableStaticColumns(idx).map((col) => (
                  <div key={col} className="flex items-center gap-1 mb-1">
                    <span className="text-xs text-white w-24 truncate" title={col}>
                      {col}:
                    </span>
                    <input
                      type="text"
                      placeholder={localized.nodeEditorValuePlaceholder || "value"}
                      value={output.staticValues?.[col] || ""}
                      onChange={(e) => updateStaticValue(idx, col, e.target.value)}
                      className="flex-1 bg-gray-600 border border-gray-500 text-white text-xs rounded px-1 py-0.5"
                    />
                  </div>
                ))}
                {getAvailableStaticColumns(idx).length === 0 && (
                  <div className="text-xs text-gray-500 text-center py-1">
                    {localized.nodeEditorAllColumnsMapped || "All columns mapped"}
                  </div>
                )}
              </div>
            </div>
          ))}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutputsLabel || "Outputs:"} {outputCount}{" "}
        {localized.nodeEditorTableSelections || "TableSelections"}
      </div>

      {/* Output Handles */}
      {outputTables.map((output, idx) => (
        <Handle
          key={output.handleId}
          type="source"
          position={Position.Right}
          id={output.handleId}
          className="w-3 h-3 bg-green-500"
          data-output-type="TableSelection"
          style={{
            top: `${30 + (idx * 60) / (outputCount - 1 || 1)}%`,
            position: "absolute",
            right: -6,
          }}
        />
      ))}
    </div>
  );
};

export const AddNewColumnNode: React.FC<{ data: AddNewColumnNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const defaultTableVersions = useDefaultTableVersions();
  const [transformations, setTransformations] = useState<AddColumnTransformation[]>(data.transformations || []);
  const [columnNames, setColumnNames] = useState<string[]>(data.columnNames || []);

  // Sync local state with prop changes
  React.useEffect(() => {
    if (data.transformations !== undefined) setTransformations(data.transformations);
  }, [data.transformations]);

  // Extract column names from connected input
  React.useEffect(() => {
    if (data.columnNames && data.columnNames.length > 0) {
      setColumnNames(data.columnNames);
    } else if (data.connectedTableName && data.DBNameToDBVersions) {
      const tableVersions = data.DBNameToDBVersions[data.connectedTableName];
      if (tableVersions && tableVersions.length > 0) {
        const selectedVersion = getTableVersion(data.connectedTableName, tableVersions, defaultTableVersions);
        const tableFields = selectedVersion?.fields || [];
        const fieldNames = tableFields.map((field) => field.name);
        setColumnNames(fieldNames);
      }
    }
  }, [data.columnNames, data.connectedTableName, data.DBNameToDBVersions]);

  // Sync transformations to node data and update output column names
  React.useEffect(() => {
    // Calculate extended column names (original + new columns from transformations)
    // Use inputColumnNames (from source) as base, not data.columnNames (which may already include previous new columns)
    const newColumns = transformations
      .filter(
        (t) =>
          t.transformationType !== "filterequal" &&
          t.transformationType !== "filternotequal" &&
          t.overwriteSource !== true,
      )
      .map((t) => t.outputColumnName)
      .filter((name) => name && name.trim() !== "");

    // Without inputColumnNames the base has to come from columnNames, which already holds the
    // columns this effect appended last time. Stripping them first makes the result idempotent -
    // otherwise each run appends again, columnNames grows without bound, and the effect retriggers
    // itself through its own dependency.
    const newColumnNames = new Set(newColumns);
    const originalColumns =
      data.inputColumnNames && data.inputColumnNames.length > 0
        ? data.inputColumnNames
        : (data.columnNames || []).filter((name) => !newColumnNames.has(name));

    const extendedColumnNames = [...originalColumns, ...newColumns];

    if (JSON.stringify(extendedColumnNames) === JSON.stringify(data.columnNames)) {
      dispatchNodeDataUpdate(data, { nodeId: id, transformations });
      return;
    }

    dispatchNodeDataUpdate(data, {
      nodeId: id,
      transformations,
      columnNames: extendedColumnNames,
    });
  }, [transformations, id, data.inputColumnNames, data.columnNames]);

  const addTransformation = () => {
    const newTransformation: AddColumnTransformation = {
      id: `trans_${Date.now()}`,
      sourceColumn: columnNames[0] || "",
      transformationType: "none",
      outputColumnName: `new_column_${transformations.length + 1}`,
    };
    setTransformations([...transformations, newTransformation]);
  };

  const removeTransformation = (transId: string) => {
    setTransformations(transformations.filter((t) => t.id !== transId));
  };

  const moveTransformationUp = (transId: string) => {
    const index = transformations.findIndex((t) => t.id === transId);
    if (index <= 0) return;

    const newTransformations = [...transformations];
    [newTransformations[index - 1], newTransformations[index]] = [
      newTransformations[index],
      newTransformations[index - 1],
    ];
    setTransformations(newTransformations);
  };

  const moveTransformationDown = (transId: string) => {
    const index = transformations.findIndex((t) => t.id === transId);
    if (index < 0 || index >= transformations.length - 1) return;

    const newTransformations = [...transformations];
    [newTransformations[index], newTransformations[index + 1]] = [
      newTransformations[index + 1],
      newTransformations[index],
    ];
    setTransformations(newTransformations);
  };

  const updateTransformation = (transId: string, updates: Partial<AddColumnTransformation>) => {
    setTransformations(transformations.map((t) => (t.id === transId ? { ...t, ...updates } : t)));
  };

  return (
    <div className="bg-gray-700 border-2 border-cyan-600 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">
        {data.label || localized.nodeEditorNodeAddNewColumnLabel || "Add Or Transform Columns"}
      </div>

      {/* Transformations Section */}
      <div className="mb-3">
        <div className="flex items-center justify-between mb-2">
          <label className="text-xs text-gray-300">{localized.nodeEditorNewColumnsLabel || "New Columns:"}</label>
          <button
            onClick={addTransformation}
            className="text-xs bg-cyan-600 hover:bg-cyan-700 text-white px-2 py-1 rounded"
          >
            + {localized.nodeEditorAddColumn || "Add Column"}
          </button>
        </div>

        <div className="space-y-2 max-h-96 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {transformations.map((trans, transIndex) => {
            // Build available source columns for this transformation
            // Include original INPUT columns (not including new columns from transformations)
            // + output columns from PREVIOUS transformations only
            const inputColumns = [...new Set(data.inputColumnNames || columnNames || [])];
            const previousTransformationColumns = [
              ...new Set(
                transformations
                  .slice(0, transIndex)
                  .map((t) => t.outputColumnName)
                  .filter((name) => name && name.trim() !== "" && !inputColumns.includes(name)),
              ),
            ];

            return (
              <div key={trans.id} className="bg-gray-800 p-2 rounded border border-gray-600">
                <div className="flex items-center justify-between mb-1">
                  <span className="text-xs text-gray-400">
                    → {trans.overwriteSource ? trans.sourceColumn || "?" : trans.outputColumnName}
                  </span>
                  <div className="flex items-center gap-1">
                    <button
                      onClick={() => moveTransformationUp(trans.id)}
                      disabled={transIndex === 0}
                      className={`text-xs ${
                        transIndex === 0 ? "text-gray-600 cursor-not-allowed" : "text-blue-400 hover:text-blue-300"
                      }`}
                      title={localized.nodeEditorMoveUp || "Move up"}
                    >
                      ▲
                    </button>
                    <button
                      onClick={() => moveTransformationDown(trans.id)}
                      disabled={transIndex === transformations.length - 1}
                      className={`text-xs ${
                        transIndex === transformations.length - 1
                          ? "text-gray-600 cursor-not-allowed"
                          : "text-blue-400 hover:text-blue-300"
                      }`}
                      title={localized.nodeEditorMoveDown || "Move down"}
                    >
                      ▼
                    </button>
                    <button
                      onClick={() => removeTransformation(trans.id)}
                      className="text-xs text-red-400 hover:text-red-300"
                      title={localized.remove || "Remove"}
                    >
                      ✕
                    </button>
                  </div>
                </div>

                <label className="flex items-center gap-2 cursor-pointer mb-1">
                  <input
                    type="checkbox"
                    checked={trans.overwriteSource === true}
                    onChange={(e) => updateTransformation(trans.id, { overwriteSource: e.target.checked })}
                    className="w-3 h-3"
                  />
                  <span className="text-xs text-white">
                    {localized.nodeEditorOverwriteSourceColumn || "Overwrite the source column"}
                  </span>
                </label>

                <div className="flex items-center gap-1 mb-1">
                  <select
                    value={trans.conditionColumn || ""}
                    onChange={(e) =>
                      updateTransformation(trans.id, {
                        conditionColumn: e.target.value,
                        conditionOperator: trans.conditionOperator || "startsWith",
                      })
                    }
                    className="flex-1 bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                    title={
                      localized.nodeEditorTransformConditionTooltip ||
                      "Apply this transformation only to rows where the condition holds. Other rows keep their value - unlike a filter transformation, which removes the row entirely."
                    }
                  >
                    <option value="">{localized.nodeEditorTransformConditionAlways || "always"}</option>
                    {inputColumns.map((col: string) => (
                      <option key={col} value={col}>
                        {col}
                      </option>
                    ))}
                  </select>
                  {trans.conditionColumn && (
                    <>
                      <select
                        value={trans.conditionOperator || "startsWith"}
                        onChange={(e) =>
                          updateTransformation(trans.id, {
                            conditionOperator: e.target.value as AddColumnTransformation["conditionOperator"],
                          })
                        }
                        className="bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                      >
                        <option value="startsWith">{localized.nodeEditorConditionStartsWith || "starts with"}</option>
                        <option value="equals">{localized.nodeEditorConditionEquals || "equals"}</option>
                        <option value="notEquals">{localized.nodeEditorConditionNotEquals || "not equals"}</option>
                        <option value="contains">{localized.nodeEditorConditionContains || "contains"}</option>
                      </select>
                      <input
                        type="text"
                        value={trans.conditionValue || ""}
                        onChange={(e) => updateTransformation(trans.id, { conditionValue: e.target.value })}
                        placeholder={localized.nodeEditorValuePlaceholder || "value"}
                        className="w-20 bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                      />
                    </>
                  )}
                </div>

                <select
                  value={trans.sourceColumn}
                  onChange={(e) => updateTransformation(trans.id, { sourceColumn: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                >
                  <option value="">{localized.nodeEditorSelectSourceColumn || "Select source column..."}</option>
                  {inputColumns.map((col: string) => (
                    <option key={col} value={col}>
                      {col}
                    </option>
                  ))}
                  {previousTransformationColumns.map((colName) => (
                    <option key={colName} value={colName}>
                      {colName} ({localized.nodeEditorFromTransformation || "from transformation"})
                    </option>
                  ))}
                </select>

                <select
                  value={trans.transformationType}
                  onChange={(e) =>
                    updateTransformation(trans.id, {
                      transformationType: e.target.value as
                        | "none"
                        | "prefix"
                        | "suffix"
                        | "add"
                        | "subtract"
                        | "multiply"
                        | "divide"
                        | "rename_whole"
                        | "rename_substring"
                        | "replace_substring_whole"
                        | "regex_replace"
                        | "filterequal"
                        | "filternotequal",
                    })
                  }
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                >
                  <option value="none">
                    {localized.nodeEditorTransformationNonePassThrough || "None (pass through)"}
                  </option>
                  <option value="prefix">{localized.nodeEditorTransformationAddPrefix || "Add Prefix"}</option>
                  <option value="suffix">{localized.nodeEditorTransformationAddSuffix || "Add Suffix"}</option>
                  <option value="add">{localized.nodeEditorTransformationAddNumber || "Add Number (+)"}</option>
                  <option value="subtract">
                    {localized.nodeEditorTransformationSubtractNumber || "Subtract Number (-)"}
                  </option>
                  <option value="multiply">{localized.nodeEditorTransformationMultiply || "Multiply (*)"}</option>
                  <option value="divide">{localized.nodeEditorTransformationDivide || "Divide (/)"}</option>
                  <option value="rename_whole">
                    {localized.nodeEditorTransformationRenameWhole || "Rename (whole text with new value)"}
                  </option>
                  <option value="rename_substring">
                    {localized.nodeEditorTransformationRenameSubstring ||
                      "Rename (if substring present replace with substring)"}
                  </option>
                  <option value="replace_substring_whole">
                    {localized.nodeEditorTransformationReplaceIfContainsWhole ||
                      "Replace if contains (replace whole value if substring found)"}
                  </option>
                  <option value="regex_replace">
                    {localized.nodeEditorTransformationRegexReplace || "Regex Replace"}
                  </option>
                  <option value="filterequal">
                    {localized.nodeEditorTransformationFilterRowsEqual || "Filter Rows: Equal (skip if equal)"}
                  </option>
                  <option value="filternotequal">
                    {localized.nodeEditorTransformationFilterRowsNotEqual ||
                      "Filter Rows: Not Equal (skip if not equal)"}
                  </option>
                </select>

                {trans.transformationType === "prefix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorPrefixPlaceholder || "Prefix..."}
                    value={trans.prefix || ""}
                    onChange={(e) => updateTransformation(trans.id, { prefix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "suffix" && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorSuffixPlaceholder || "Suffix..."}
                    value={trans.suffix || ""}
                    onChange={(e) => updateTransformation(trans.id, { suffix: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {(trans.transformationType === "add" ||
                  trans.transformationType === "subtract" ||
                  trans.transformationType === "multiply" ||
                  trans.transformationType === "divide") && (
                  <input
                    type="number"
                    placeholder={localized.nodeEditorNumberValuePlaceholder || "Number value..."}
                    value={trans.numericValue ?? ""}
                    onChange={(e) => updateTransformation(trans.id, { numericValue: parseFloat(e.target.value) || 0 })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                {trans.transformationType === "rename_whole" && (
                  <>
                    <input
                      type="text"
                      placeholder={localized.nodeEditorMatchValueExactPlaceholder || "Match value (exact match)..."}
                      value={trans.matchValue || ""}
                      onChange={(e) => updateTransformation(trans.id, { matchValue: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                    <input
                      type="text"
                      placeholder={localized.nodeEditorReplaceWithPlaceholder || "Replace with..."}
                      value={trans.replaceValue || ""}
                      onChange={(e) => updateTransformation(trans.id, { replaceValue: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                  </>
                )}

                {trans.transformationType === "rename_substring" && (
                  <>
                    <input
                      type="text"
                      placeholder={localized.nodeEditorFindSubstringPlaceholder || "Find substring..."}
                      value={trans.findSubstring || ""}
                      onChange={(e) => updateTransformation(trans.id, { findSubstring: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                    <input
                      type="text"
                      placeholder={localized.nodeEditorReplaceWithPlaceholder || "Replace with..."}
                      value={trans.replaceValue || ""}
                      onChange={(e) => updateTransformation(trans.id, { replaceValue: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                  </>
                )}

                {trans.transformationType === "replace_substring_whole" && (
                  <>
                    <input
                      type="text"
                      placeholder={localized.nodeEditorIfContainsSubstringPlaceholder || "If contains substring..."}
                      value={trans.findSubstring || ""}
                      onChange={(e) => updateTransformation(trans.id, { findSubstring: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                    <input
                      type="text"
                      placeholder={
                        localized.nodeEditorReplaceEntireValueWithPlaceholder || "Replace entire value with..."
                      }
                      value={trans.replaceValue || ""}
                      onChange={(e) => updateTransformation(trans.id, { replaceValue: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                  </>
                )}

                {trans.transformationType === "regex_replace" && (
                  <>
                    <input
                      type="text"
                      placeholder={
                        localized.nodeEditorRegexPatternPlaceholder || "Regex pattern (e.g., wh_(\\w+)_emp)..."
                      }
                      value={trans.regexPattern || ""}
                      onChange={(e) => updateTransformation(trans.id, { regexPattern: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                    <input
                      type="text"
                      placeholder={
                        localized.nodeEditorRegexReplacementPlaceholder || "Replacement (supports $1, $2, etc.)..."
                      }
                      value={trans.regexReplacement || ""}
                      onChange={(e) => updateTransformation(trans.id, { regexReplacement: e.target.value })}
                      className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                    />
                  </>
                )}

                {(trans.transformationType === "filterequal" || trans.transformationType === "filternotequal") && (
                  <input
                    type="text"
                    placeholder={localized.nodeEditorFilterValue || "Filter value..."}
                    value={trans.filterValue || ""}
                    onChange={(e) => updateTransformation(trans.id, { filterValue: e.target.value })}
                    className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1 mb-1"
                  />
                )}

                <input
                  type="text"
                  placeholder={localized.nodeEditorOutputColumnNamePlaceholder || "Output column name..."}
                  value={trans.outputColumnName}
                  onChange={(e) => updateTransformation(trans.id, { outputColumnName: e.target.value })}
                  className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
                />
              </div>
            );
          })}

          {transformations.length === 0 && (
            <div className="text-xs text-gray-500 text-center py-2">
              {localized.nodeEditorNoColumnsYetClickAddColumn || "No columns yet - click Add Column"}
            </div>
          )}
        </div>
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"}{" "}
        {localized.nodeEditorAllOriginalColumnsPlusNew || "All original columns +"}{" "}
        {transformations.filter((t) => !["filterequal", "filternotequal"].includes(t.transformationType)).length}{" "}
        {localized.nodeEditorNewLowercase || "new"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-cyan-500"
        data-output-type="TableSelection"
        style={{
          position: "absolute",
          right: -6,
          top: "50%",
        }}
      />
    </div>
  );
};

// Custom Schema node component
export const CustomSchemaNode: React.FC<{ data: CustomSchemaNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [columns, setColumns] = useState<Array<CustomSchemaColumnWithId>>(data.schemaColumns || []);

  React.useEffect(() => {
    if (data.schemaColumns) {
      setColumns(data.schemaColumns);
    }
  }, [data.schemaColumns]);

  const addColumn = () => {
    const newColumn = {
      id: `col_${Date.now()}`,
      name: "",
      type: "StringU8" as SCHEMA_FIELD_TYPE,
    } as CustomSchemaColumnWithId;
    const newColumns = [...columns, newColumn];
    setColumns(newColumns);

    dispatchNodeDataUpdate(data, { nodeId: id, schemaColumns: newColumns });
  };

  const removeColumn = (colId: string) => {
    const newColumns = columns.filter((col) => col.id !== colId);
    setColumns(newColumns);

    dispatchNodeDataUpdate(data, { nodeId: id, schemaColumns: newColumns });
  };

  const updateColumn = (colId: string, field: "name" | "type", value: string) => {
    const newColumns = columns.map((col) => (col.id === colId ? { ...col, [field]: value } : col));
    setColumns(newColumns);

    dispatchNodeDataUpdate(data, { nodeId: id, schemaColumns: newColumns });
  };

  return (
    <div className="bg-gray-700 border-2 border-purple-600 rounded-lg p-4 min-w-[300px] max-w-[400px]">
      <div className="text-white font-medium text-sm mb-2">
        {data.label || localized.nodeEditorNodeCustomSchemaLabel || "Custom Schema"}
      </div>
      <div className="text-xs text-gray-400 mb-3">
        {localized.nodeEditorNodeCustomSchemaDescription || "Define custom table schema with column names and types"}
      </div>

      <div className="space-y-2 mb-3 max-h-64 overflow-y-auto scrollable-node-content">
        {columns.map((col) => (
          <div key={col.id} className="bg-gray-800 p-2 rounded">
            <div className="flex gap-2 mb-1">
              <input
                type="text"
                placeholder={localized.nodeEditorColumnNamePlaceholder || "Column name"}
                value={col.name}
                onChange={(e) => updateColumn(col.id, "name", e.target.value)}
                className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
              />
              <button
                onClick={() => removeColumn(col.id)}
                className="px-2 bg-red-600 hover:bg-red-700 text-white text-xs rounded"
              >
                ×
              </button>
            </div>
            <select
              value={col.type}
              onChange={(e) => updateColumn(col.id, "type", e.target.value as SCHEMA_FIELD_TYPE)}
              className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
            >
              <option value="StringU8">StringU8 (String)</option>
              <option value="StringU16">StringU16 (Long String)</option>
              <option value="OptionalStringU8">OptionalStringU8</option>
              <option value="I32">I32 (Integer)</option>
              <option value="I64">I64 (Long Integer)</option>
              <option value="I16">I16 (Short Integer)</option>
              <option value="F32">F32 (Float)</option>
              <option value="F64">F64 (Double)</option>
              <option value="Boolean">Boolean</option>
              <option value="ColourRGB">ColourRGB</option>
            </select>
          </div>
        ))}
      </div>

      <button
        onClick={addColumn}
        className="w-full py-2 bg-purple-600 hover:bg-purple-700 text-white text-sm rounded font-medium"
      >
        {localized.nodeEditorAddColumn || "Add Column"}
      </button>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorCustomSchema || "Custom Schema"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-purple-500"
        data-output-type="CustomSchema"
      />
    </div>
  );
};

// Read TSV From Pack node component
export const ReadTSVFromPackNode: React.FC<{
  data: ReadTSVFromPackNodeData;
  id: string;
}> = ({ data, id }) => {
  const localized = useLocalizations();
  const [tsvFileName, setTsvFileName] = useState(data.tsvFileName || "");
  const [schemaColumns, setSchemaColumns] = useState<Array<{ name: string; type: SCHEMA_FIELD_TYPE }>>(
    data.schemaColumns || [],
  );
  const [tableName, setTableName] = useState<string>(data.tableName || "");

  React.useEffect(() => {
    if (data.tsvFileName !== undefined) setTsvFileName(data.tsvFileName);
    if (data.schemaColumns !== undefined) setSchemaColumns(data.schemaColumns);
    if (data.tableName !== undefined) setTableName(data.tableName);
  }, [data.tsvFileName, data.schemaColumns, data.tableName]);

  const handleFileNameChange = (event: React.ChangeEvent<HTMLInputElement>) => {
    const newValue = event.target.value;
    setTsvFileName(newValue);

    dispatchNodeDataUpdate(data, { nodeId: id, tsvFileName: newValue });
  };

  return (
    <div className="bg-gray-700 border-2 border-indigo-600 rounded-lg p-4 min-w-[250px]">
      <Handle
        type="target"
        position={Position.Left}
        id="input-schema"
        className="w-3 h-3 bg-purple-500"
        data-input-type="CustomSchema"
        style={{ top: "30%", position: "absolute", left: -6 }}
      />
      <Handle
        type="target"
        position={Position.Left}
        id="input-packs"
        className="w-3 h-3 bg-blue-500"
        data-input-type="PackFiles"
        style={{ top: "70%", position: "absolute", left: -6 }}
      />

      <div className="text-white font-medium text-sm mb-2">
        {data.label || localized.nodeEditorNodeReadTSVFromPackLabel || "Read TSV From Pack"}
      </div>
      <div className="text-xs text-gray-400 mb-2">
        <div>
          {localized.nodeEditorSchemaLabel || "Schema:"} {localized.nodeEditorCustomSchema || "CustomSchema"}
        </div>
        <div>
          {localized.nodeEditorPacksLabel || "Packs:"} {localized.nodeEditorPackFiles || "PackFiles"}
        </div>
      </div>

      <input
        type="text"
        placeholder={localized.nodeEditorFullTsvFilePathPlaceholder || "Full TSV file path (e.g., my_data/data.tsv)"}
        value={tsvFileName}
        onChange={handleFileNameChange}
        className="w-full p-2 mb-2 text-sm bg-gray-600 text-white border border-gray-500 rounded"
      />

      <div className="mb-3">
        <label className="text-xs text-gray-400 block mb-1">
          {localized.nodeEditorTableNameOptionalLabel || "Table Name (optional):"}
        </label>
        <input
          type="text"
          placeholder={localized.nodeEditorAutoGeneratedIfEmptyPlaceholder || "Auto-generated if empty"}
          value={tableName}
          onChange={(e) => {
            const newName = e.target.value;
            setTableName(newName);
            dispatchNodeDataUpdate(data, { nodeId: id, tableName: newName });
          }}
          className="w-full p-1.5 text-xs bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-indigo-400"
        />
      </div>

      {schemaColumns.length > 0 && (
        <div className="mb-3">
          <div className="text-xs text-gray-400 mb-1">
            {(localized.nodeEditorExpectedColumnsCount || "Expected columns ({{count}}):").replace(
              "{{count}}",
              String(schemaColumns.length),
            )}
          </div>
          <div className="max-h-32 overflow-y-auto bg-gray-800 rounded p-2 scrollable-node-content">
            {schemaColumns.map((col, idx) => (
              <div key={idx} className="text-xs text-gray-300">
                • {col.name} ({col.type})
              </div>
            ))}
          </div>
        </div>
      )}

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-teal-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

type NativePatchTemplateDescriptor = {
  path: string;
  id: string;
  version: string;
  name: string;
  fingerprint: string;
  scalars: Array<{
    id: string;
    parameter: string;
    type: "bool" | "u32" | "i32" | "f32" | "ascii_key_list";
    default?: unknown;
    min?: number;
    max?: number;
    capacity?: number;
    max_key_bytes?: number;
  }>;
  tables: Array<{
    id: string;
    table_name: string;
    parameter: string;
    max_rows: number;
    group_by: string;
    value_column: string;
    columns: Array<{ name: string; type: string; max_bytes?: number }>;
  }>;
};

/** Selects a validated pack template and exposes its declared scalar and table inputs. */
export const NativePatchFlowNode: React.FC<{
  data: NativePatchFlowNodeData;
  id: string;
}> = ({ data, id }) => {
  const mods = useAppSelector((state) => state.app.currentPreset.mods).filter((mod) => mod.isEnabled);
  const flowSourcePack = useFlowSourcePack();
  const flowOptions = useFlowOptions();
  const updateNodeInternals = useUpdateNodeInternals();
  const [selectedPackName, setSelectedPackName] = useState(data.selectedPackName || "");
  const [templatePath, setTemplatePath] = useState(data.templatePath || "");
  const [templates, setTemplates] = useState<NativePatchTemplateDescriptor[]>([]);
  const [templateErrors, setTemplateErrors] = useState<Array<{ path: string; error: string }>>([]);
  const [loadError, setLoadError] = useState("");
  const [loading, setLoading] = useState(false);
  const [scalarValues, setScalarValues] = useState<Record<string, unknown>>(data.scalarValues || {});
  const [scalarTextDrafts, setScalarTextDrafts] = useState<Record<string, string>>(() =>
    Object.fromEntries(
      Object.entries(data.scalarValues || {}).map(([key, value]) => [
        key,
        Array.isArray(value) ? value.join("\n") : "",
      ]),
    ),
  );
  const [scalarOptionBindings, setScalarOptionBindings] = useState<Record<string, string>>(
    data.scalarOptionBindings || {},
  );
  const [tableBindings, setTableBindings] = useState<string[]>(data.tableBindings || []);

  useEffect(() => {
    setSelectedPackName(data.selectedPackName || "");
    setTemplatePath(data.templatePath || "");
    setScalarValues(data.scalarValues || {});
    setScalarTextDrafts((currentDrafts) => {
      const incomingValues = data.scalarValues || {};
      const nextDrafts = Object.fromEntries(
        Object.entries(incomingValues).map(([key, value]) => {
          const current = currentDrafts[key];
          const sameNormalizedList =
            Array.isArray(value) &&
            current !== undefined &&
            JSON.stringify(splitMultilineOptionValue(current)) === JSON.stringify(value);
          return [key, sameNormalizedList ? current : Array.isArray(value) ? value.join("\n") : ""];
        }),
      );
      return nextDrafts;
    });
    setScalarOptionBindings(data.scalarOptionBindings || {});
    setTableBindings(data.tableBindings || []);
  }, [data.selectedPackName, data.templatePath, data.scalarValues, data.scalarOptionBindings, data.tableBindings]);

  const selectedMod = mods.find((mod) => mod.name === selectedPackName);
  const templatePackPath = selectedPackName ? selectedMod?.path : flowSourcePack.path;
  useEffect(() => {
    let cancelled = false;
    setTemplates([]);
    setTemplateErrors([]);
    setLoadError("");
    if (!templatePackPath) {
      setLoading(false);
      return;
    }
    setLoading(true);
    const request = window.api?.listNativePatchFlowTemplates(templatePackPath);
    if (!request) {
      setLoadError("Template discovery is unavailable");
      setLoading(false);
      return;
    }
    request
      .then((result) => {
        if (cancelled) return;
        if (!result?.success) {
          setLoadError(result?.error || "Unable to read native patch templates");
          return;
        }
        setTemplates((result.templates || []) as NativePatchTemplateDescriptor[]);
        setTemplateErrors(result.errors || []);
      })
      .catch((error) => {
        if (!cancelled) setLoadError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [templatePackPath]);

  const selectedTemplate = templates.find((template) => template.path === templatePath);
  const declaredTableBindings = selectedTemplate?.tables.map((table) => table.id) ?? tableBindings;
  useEffect(() => {
    updateNodeInternals(id);
  }, [id, updateNodeInternals, declaredTableBindings.join("\0"), selectedTemplate]);

  const updateNode = (patch: Partial<NativePatchFlowNodeData>) =>
    dispatchNodeDataUpdate(data, { nodeId: id, ...patch } as any);
  useEffect(() => {
    if (!selectedTemplate) return;
    const nextBindings = selectedTemplate.tables.map((table) => table.id);
    const tableSchemas = Object.fromEntries(
      selectedTemplate.tables.map((table) => [table.id, nativePatchColumnsToSchema(table.columns)]),
    );
    if (
      JSON.stringify(nextBindings) === JSON.stringify(data.tableBindings || []) &&
      JSON.stringify(tableSchemas) === JSON.stringify(data.tableSchemas || {})
    )
      return;
    setTableBindings(nextBindings);
    updateNode({ tableBindings: nextBindings, tableSchemas });
  }, [selectedTemplate, data.tableBindings, data.tableSchemas]);
  const selectPack = (packName: string) => {
    setSelectedPackName(packName);
    setTemplatePath("");
    setScalarValues({});
    setScalarOptionBindings({});
    setTableBindings([]);
    updateNode({
      selectedPackName: packName,
      templatePath: "",
      scalarValues: {},
      scalarOptionBindings: {},
      tableBindings: [],
      tableSchemas: {},
    });
  };
  const selectTemplate = (nextPath: string) => {
    setTemplatePath(nextPath);
    const nextTemplate = templates.find((template) => template.path === nextPath);
    const defaults = Object.fromEntries((nextTemplate?.scalars || []).map((scalar) => [scalar.id, scalar.default]));
    const textDrafts = Object.fromEntries(
      (nextTemplate?.scalars || [])
        .filter((scalar) => scalar.type === "ascii_key_list")
        .map((scalar) => [scalar.id, Array.isArray(scalar.default) ? scalar.default.join("\n") : ""]),
    );
    const bindings = (nextTemplate?.tables || []).map((table) => table.id);
    setScalarValues(defaults);
    setScalarTextDrafts(textDrafts);
    setScalarOptionBindings({});
    setTableBindings(bindings);
    updateNode({
      templatePath: nextPath,
      scalarValues: defaults,
      scalarOptionBindings: {},
      tableBindings: bindings,
      tableSchemas: Object.fromEntries(
        (nextTemplate?.tables || []).map((table) => [table.id, nativePatchColumnsToSchema(table.columns)]),
      ),
    });
  };
  const setScalarValue = (inputId: string, value: unknown) => {
    const next = { ...scalarValues, [inputId]: value };
    setScalarValues(next);
    updateNode({ scalarValues: next });
  };
  const setOptionBinding = (inputId: string, optionId: string) => {
    const next = { ...scalarOptionBindings };
    if (optionId) next[inputId] = optionId;
    else delete next[inputId];
    setScalarOptionBindings(next);
    updateNode({ scalarOptionBindings: next });
  };
  const compatibleOptions = (type: NativePatchTemplateDescriptor["scalars"][number]["type"]) =>
    flowOptions.filter((option) =>
      type === "bool"
        ? option.type === "checkbox"
        : type === "ascii_key_list"
          ? option.type === "multiline"
          : option.type === "range",
    );

  return (
    <div className="bg-gray-700 border-2 border-violet-600 rounded-lg p-4 min-w-[300px] max-w-[440px]">
      {/* Keep first so legacy connections without a source handle ID still use the patch output. */}
      <Handle
        type="source"
        position={Position.Right}
        id="output"
        className="w-3 h-3 bg-teal-500"
        data-output-type="TableSelection"
        title="Configured patch for Save Changes"
      />
      {declaredTableBindings.map((binding, index) => (
        <React.Fragment key={binding}>
          {!selectedTemplate && (
            <Handle
              type="target"
              position={Position.Left}
              id={`input-table:${binding}`}
              className="w-3 h-3 bg-teal-500"
              data-input-type="TableSelection"
              style={{ top: 150 + index * 36, left: -6 }}
            />
          )}
        </React.Fragment>
      ))}
      <div className="text-white font-medium text-sm mb-2">{data.label || "Native Patch"}</div>
      <div className="text-xs text-gray-400 mb-3">
        Choose a validated template. Empty pack selection uses the pack that owns this flow.
      </div>
      <label className="text-xs text-gray-300 block mb-1" htmlFor={`${id}-source-pack`}>
        Template pack
      </label>
      <select
        id={`${id}-source-pack`}
        value={selectedPackName}
        onChange={(event) => selectPack(event.target.value)}
        className="w-full p-2 mb-3 text-xs bg-gray-800 text-white border border-gray-600 rounded"
      >
        <option value="">
          Flow's owning pack
          {flowSourcePack.name ? ` (${flowSourcePack.name})` : ""}
        </option>
        {mods.map((mod) => (
          <option key={mod.path} value={mod.name}>
            {mod.humanName || mod.name}
          </option>
        ))}
      </select>
      <label className="text-xs text-gray-300 block mb-1" htmlFor={`${id}-template`}>
        Native Patch template
      </label>
      <select
        id={`${id}-template`}
        value={templatePath}
        onChange={(event) => selectTemplate(event.target.value)}
        disabled={!templatePackPath || loading || templates.length === 0}
        className="w-full p-2 mb-2 text-xs bg-gray-800 text-white border border-gray-600 rounded disabled:opacity-60"
      >
        <option value="">{loading ? "Loading templates…" : "Select a template…"}</option>
        {templates.map((template) => (
          <option key={template.path} value={template.path}>
            {template.name} · {template.id} v{template.version}
          </option>
        ))}
      </select>
      {loadError && <div className="text-xs text-red-300 mb-2">{loadError}</div>}
      {!templatePackPath && (
        <div className="text-xs text-amber-300 mb-2">Open a flow from a pack or select an enabled mod pack.</div>
      )}
      {templateErrors.length > 0 && (
        <details className="text-xs text-amber-200 mb-2">
          <summary>
            {templateErrors.length} invalid template
            {templateErrors.length === 1 ? "" : "s"} skipped
          </summary>
          {templateErrors.slice(0, 4).map((entry) => (
            <div key={entry.path}>
              {entry.path}: {entry.error}
            </div>
          ))}
        </details>
      )}
      {selectedTemplate && (
        <>
          {selectedTemplate.scalars.length > 0 && (
            <div className="text-xs font-medium text-gray-200 mt-3 mb-1">Scalar inputs</div>
          )}
          <div className="space-y-3">
            {selectedTemplate.scalars.map((scalar) => {
              const boundOption = scalarOptionBindings[scalar.id] || "";
              const options = compatibleOptions(scalar.type);
              const value = scalarValues[scalar.id] ?? scalar.default;
              return (
                <div key={scalar.id} className="rounded bg-gray-800 p-2">
                  <label htmlFor={`${id}-scalar-${scalar.id}`} className="text-xs text-gray-200 mb-1 block">
                    {scalar.id} <span className="text-gray-500">({scalar.type})</span>
                  </label>
                  {scalar.type === "bool" ? (
                    <label className="flex items-center gap-2 text-xs text-gray-300">
                      <input
                        id={`${id}-scalar-${scalar.id}`}
                        type="checkbox"
                        checked={value === true}
                        disabled={!!boundOption}
                        onChange={(event) => setScalarValue(scalar.id, event.target.checked)}
                      />
                      Enabled
                    </label>
                  ) : scalar.type === "ascii_key_list" ? (
                    <textarea
                      id={`${id}-scalar-${scalar.id}`}
                      rows={3}
                      value={scalarTextDrafts[scalar.id] ?? (Array.isArray(value) ? value.join("\n") : "")}
                      disabled={!!boundOption}
                      onChange={(event) => {
                        const draft = event.target.value;
                        setScalarTextDrafts((current) => ({
                          ...current,
                          [scalar.id]: draft,
                        }));
                        setScalarValue(scalar.id, splitMultilineOptionValue(draft));
                      }}
                      className="w-full p-1.5 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                      placeholder={`Up to ${scalar.capacity ?? "?"} keys`}
                    />
                  ) : (
                    <input
                      id={`${id}-scalar-${scalar.id}`}
                      type="number"
                      value={typeof value === "number" ? value : ""}
                      min={scalar.min}
                      max={scalar.max}
                      step={scalar.type === "f32" ? "any" : 1}
                      disabled={!!boundOption}
                      onChange={(event) =>
                        setScalarValue(scalar.id, event.target.value === "" ? "" : Number(event.target.value))
                      }
                      className="w-full p-1.5 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                  )}
                  {(options.length > 0 || !!boundOption) && (
                    <select
                      value={boundOption}
                      onChange={(event) => setOptionBinding(scalar.id, event.target.value)}
                      className="w-full mt-2 p-1.5 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    >
                      <option value="">Use fixed value</option>
                      {boundOption && !options.some((option) => option.id === boundOption) && (
                        <option value={boundOption}>Unavailable flow option: {boundOption}</option>
                      )}
                      {options.map((option) => (
                        <option key={option.id} value={option.id}>
                          {option.name}
                        </option>
                      ))}
                    </select>
                  )}
                </div>
              );
            })}
          </div>
          {selectedTemplate.tables.length > 0 && (
            <div className="text-xs font-medium text-gray-200 mt-3 mb-1">Table inputs</div>
          )}
          <div className="space-y-2">
            {selectedTemplate.tables.map((table, index) => (
              <div key={table.id} className="relative rounded bg-gray-800 p-2 pl-3" style={{ minHeight: 36 }}>
                <Handle
                  type="target"
                  position={Position.Left}
                  id={`input-table:${table.id}`}
                  className="w-3 h-3 bg-teal-500"
                  data-input-type="TableSelection"
                  style={{
                    left: -6,
                    top: "50%",
                    transform: "translateY(-50%)",
                  }}
                />
                <div className="text-xs text-gray-200">
                  {table.id} <span className="text-gray-500">· {table.table_name}</span>
                </div>
                <div className="text-[11px] text-purple-300 text-right pr-2">Schema →</div>
                <Handle
                  type="source"
                  position={Position.Right}
                  id={`output-schema:${table.id}`}
                  className="w-3 h-3 bg-purple-500"
                  data-output-type="CustomSchema"
                  title={`Custom Schema for ${table.id}`}
                  style={{ right: -6, top: "50%", transform: "translateY(-50%)" }}
                />
                <div className="text-[11px] text-gray-400">
                  Connect a TableSelection with{" "}
                  {table.columns.map((column) => `${column.name} (${column.type})`).join(", ")} · max {table.max_rows}{" "}
                  rows
                </div>
                <span className="sr-only">Table input {index + 1}</span>
              </div>
            ))}
          </div>
        </>
      )}
      <div className="mt-3 text-xs text-gray-400">
        Connect Save Changes to save the configured patch into a pack. Leave patch output unconnected to apply at game
        startup.
        <span
          tabIndex={0}
          aria-label="How saving and startup application work"
          className="ml-1 px-1 text-[10px] leading-none text-gray-300 border border-gray-500 rounded-full cursor-help select-none align-middle focus:outline-hidden focus:ring-1 focus:ring-blue-500"
          title={
            "Run manually with Save Changes: the current resolved scalar values and table rows, including flow option values, are saved with the patch template and payload in the output pack. WHMM applies those saved values when the pack is enabled for launch. Changing the source inputs does not update that pack until the flow is run and saved again.\n\n" +
            "Run manually without Save Changes: the node validates its inputs and builds a preview only. It does not apply a patch or retain it for the next launch.\n\n" +
            "At game startup: an unconnected patch output sends the inputs resolved for that launch directly to the startup loader, without saving a patch pack. With Save Changes connected, WHMM generates the output pack or reuses valid cached output, then loads its saved patch settings.\n\n" +
            "Schema output connections do not prevent direct startup application."
          }
        >
          ?
        </span>
      </div>
    </div>
  );
};

// Custom Rows Input node component
export const CustomRowsInputNode: React.FC<{
  data: CustomRowsInputNodeData;
  id: string;
}> = ({ data, id }) => {
  const localized = useLocalizations();
  const [customRows, setCustomRows] = useState<Array<Record<string, string>>>(data.customRows || []);
  const [schemaColumns, setSchemaColumns] = useState<Array<{ name: string; type: SCHEMA_FIELD_TYPE }>>(
    data.schemaColumns || [],
  );
  const [tableName, setTableName] = useState<string>(data.tableName || "");

  React.useEffect(() => {
    if (data.customRows !== undefined) setCustomRows(data.customRows);
    if (data.schemaColumns !== undefined) setSchemaColumns(data.schemaColumns);
    if (data.tableName !== undefined) setTableName(data.tableName);
  }, [data.customRows, data.schemaColumns, data.tableName]);

  const addRow = () => {
    const newRow: Record<string, string> = {};
    schemaColumns.forEach((col) => {
      newRow[col.name] = "";
    });
    const newRows = [...customRows, newRow];
    setCustomRows(newRows);

    dispatchNodeDataUpdate(data, { nodeId: id, customRows: newRows });
  };

  const removeRow = (rowIdx: number) => {
    const newRows = customRows.filter((_, idx) => idx !== rowIdx);
    setCustomRows(newRows);

    dispatchNodeDataUpdate(data, { nodeId: id, customRows: newRows });
  };

  const updateCell = (rowIdx: number, colName: string, value: string) => {
    const newRows = customRows.map((row, idx) => (idx === rowIdx ? { ...row, [colName]: value } : row));
    setCustomRows(newRows);

    dispatchNodeDataUpdate(data, { nodeId: id, customRows: newRows });
  };

  return (
    <div className="bg-gray-700 border-2 border-indigo-600 rounded-lg p-4 min-w-[350px] max-w-[500px]">
      <Handle
        type="target"
        position={Position.Left}
        id="input-schema"
        className="w-3 h-3 bg-purple-500"
        data-input-type="CustomSchema"
      />

      <div className="text-white font-medium text-sm mb-2">
        {data.label || localized.nodeEditorNodeCustomRowsInputLabel || "Custom Rows Input"}
      </div>
      <div className="text-xs text-gray-400 mb-2">
        {localized.nodeEditorInput || "Input:"} {localized.nodeEditorCustomSchema || "CustomSchema"}
      </div>

      <div className="mb-3">
        <label className="text-xs text-gray-400 block mb-1">
          {localized.nodeEditorTableNameOptionalLabel || "Table Name (optional):"}
        </label>
        <input
          type="text"
          placeholder={localized.nodeEditorAutoGeneratedIfEmptyPlaceholder || "Auto-generated if empty"}
          value={tableName}
          onChange={(e) => {
            const newName = e.target.value;
            setTableName(newName);
            dispatchNodeDataUpdate(data, { nodeId: id, tableName: newName });
          }}
          className="w-full p-1.5 text-xs bg-gray-800 text-white border border-gray-600 rounded focus:outline-hidden focus:border-indigo-400"
        />
      </div>

      {schemaColumns.length === 0 ? (
        <div className="text-xs text-gray-500 p-3 bg-gray-800 rounded mb-3">
          {localized.nodeEditorConnectCustomSchemaToDefineColumns || "Connect a Custom Schema node to define columns"}
        </div>
      ) : (
        <>
          <div className="mb-3 max-h-64 overflow-y-auto scrollable-node-content">
            {customRows.map((row, rowIdx) => (
              <div key={rowIdx} className="bg-gray-800 p-2 rounded mb-2">
                <div className="flex justify-between items-center mb-1">
                  <span className="text-xs text-gray-400">
                    {(localized.nodeEditorRowNumber || "Row {{rowNumber}}").replace(
                      "{{rowNumber}}",
                      String(rowIdx + 1),
                    )}
                  </span>
                  <button
                    onClick={() => removeRow(rowIdx)}
                    className="px-2 py-1 bg-red-600 hover:bg-red-700 text-white text-xs rounded"
                  >
                    {localized.remove || "Remove"}
                  </button>
                </div>
                {schemaColumns.map((col) => (
                  <div key={col.name} className="mb-1">
                    <label className="text-xs text-gray-400">{col.name}:</label>
                    <input
                      type="text"
                      placeholder={col.type}
                      value={row[col.name] || ""}
                      onChange={(e) => updateCell(rowIdx, col.name, e.target.value)}
                      className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                  </div>
                ))}
              </div>
            ))}
          </div>

          <button
            onClick={addRow}
            className="w-full py-2 bg-indigo-600 hover:bg-indigo-700 text-white text-sm rounded font-medium"
          >
            {localized.nodeEditorAddRow || "Add Row"}
          </button>
        </>
      )}

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-teal-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const MultiFilterNode: React.FC<{ data: MultiFilterNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const updateNodeInternals = useUpdateNodeInternals();
  const [selectedColumn, setSelectedColumn] = useState(data.selectedColumn || "");
  const [splitValues, setSplitValues] = useState<MultiFilterSplitValue[]>(data.splitValues || []);
  const columnNames = data.columnNames || [];
  const nodeRef = React.useRef<HTMLDivElement>(null);
  const rowRefs = React.useRef<Map<string, HTMLDivElement>>(new Map());
  const [handlePositions, setHandlePositions] = React.useState<Map<string, number>>(new Map());

  // Sync state when data changes (e.g., when loading saved graph)
  React.useEffect(() => {
    if (data.selectedColumn !== undefined && data.selectedColumn !== selectedColumn) {
      setSelectedColumn(data.selectedColumn);
    }
    if (data.splitValues && Array.isArray(data.splitValues) && data.splitValues.length > 0) {
      const currentKey = JSON.stringify(splitValues);
      const newKey = JSON.stringify(data.splitValues);
      if (currentKey !== newKey) {
        setSplitValues(data.splitValues);
      }
    }
  }, [data]);

  // Update handle positions when rows change
  React.useLayoutEffect(() => {
    const updatePositions = () => {
      if (!nodeRef.current) return;

      const newPositions = new Map<string, number>();

      splitValues.forEach((split, index) => {
        const rowElement = rowRefs.current.get(split.id);
        if (rowElement && nodeRef.current) {
          // Calculate position using offsetTop which is relative to offsetParent
          let top = rowElement.offsetTop;
          let current: HTMLElement | null = rowElement.offsetParent as HTMLElement;

          // Walk up the tree summing offsetTops until we hit the node container
          while (current && current !== nodeRef.current && nodeRef.current.contains(current)) {
            top += current.offsetTop;
            current = current.offsetParent as HTMLElement;
          }

          // Add half the row height to get to the center
          const rowCenter = top + rowElement.offsetHeight / 2;

          // Subtract half the handle size to center the handle itself
          const handleSize = 12; // w-3 h-3

          // Additional adjustment - empirically determined offset
          const adjustment = 6;
          const topPosition = rowCenter - handleSize / 2 + adjustment;

          newPositions.set(split.id, topPosition);
        }
      });

      setHandlePositions(newPositions);
      updateNodeInternals(id);
    };

    // Delay to ensure DOM is fully rendered
    const timeoutId = setTimeout(() => {
      requestAnimationFrame(updatePositions);
    }, 0);

    return () => clearTimeout(timeoutId);
  }, [splitValues]);

  // Update React Flow internals when split values change (handles added/removed/enabled)
  React.useEffect(() => {
    updateNodeInternals(id);
  }, [splitValues, id, updateNodeInternals]);

  React.useEffect(() => {
    updateNodeInternals(id);
  });

  const handleColumnChange = (column: string) => {
    setSelectedColumn(column);
    dispatchNodeDataUpdate(data, { nodeId: id, selectedColumn: column });
  };

  const addSplitValue = () => {
    const newValue = {
      id: `split_${Date.now()}`,
      value: "",
      enabled: true,
    };
    const newSplitValues = [...splitValues, newValue];
    setSplitValues(newSplitValues);
    dispatchNodeDataUpdate(data, { nodeId: id, splitValues: newSplitValues });
  };

  const removeSplitValue = (splitId: string) => {
    const newSplitValues = splitValues.filter((s) => s.id !== splitId);
    setSplitValues(newSplitValues);
    dispatchNodeDataUpdate(data, { nodeId: id, splitValues: newSplitValues });
  };

  const updateSplitValue = (splitId: string, updates: Partial<{ value: string; enabled: boolean }>) => {
    const newSplitValues = splitValues.map((s) => (s.id === splitId ? { ...s, ...updates } : s));
    setSplitValues(newSplitValues);
    dispatchNodeDataUpdate(data, { nodeId: id, splitValues: newSplitValues });
  };

  return (
    <div
      ref={nodeRef}
      className="bg-gray-800 border-2 border-purple-500 rounded-lg p-4 min-w-[280px] max-w-[350px] relative overflow-visible"
    >
      <Handle type="target" position={Position.Left} id="input" className="w-3 h-3" />

      <div className="text-sm font-bold text-white mb-3">
        {data.label || localized.nodeEditorMultiFilterSplitByValueTitle || "Multi-Filter: Split by Value"}
      </div>

      {/* Column Selector */}
      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorSplitColumnLabel || "Split Column:"}
        </label>
        <select
          value={selectedColumn}
          onChange={(e) => handleColumnChange(e.target.value)}
          className="w-full bg-gray-700 border border-gray-600 text-white text-xs rounded p-1"
        >
          <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
          {columnNames.map((col: string) => (
            <option key={col} value={col}>
              {col}
            </option>
          ))}
        </select>
      </div>

      {/* Split Values List */}
      <div className="mb-2">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorSplitValuesLabel || "Split Values:"}
        </label>
        <div
          className="space-y-1 max-h-48 overflow-y-auto bg-gray-700 border border-gray-600 rounded p-2 scrollable-node-content"
          onWheel={stopWheelPropagation}
        >
          {splitValues.map((split) => {
            return (
              <div
                key={split.id}
                ref={(el) => {
                  if (el) {
                    rowRefs.current.set(split.id, el);
                  } else {
                    rowRefs.current.delete(split.id);
                  }
                }}
                className="flex items-center gap-1 bg-gray-800 p-1 rounded"
              >
                <input
                  type="checkbox"
                  checked={split.enabled}
                  onChange={(e) => updateSplitValue(split.id, { enabled: e.target.checked })}
                  className="w-3 h-3"
                />
                <input
                  type="text"
                  value={split.value}
                  onChange={(e) => updateSplitValue(split.id, { value: e.target.value })}
                  placeholder={localized.nodeEditorValueEllipsisPlaceholder || "Value..."}
                  className="flex-1 bg-gray-700 border border-gray-600 text-white text-xs rounded px-1 py-0.5"
                />
                <button
                  onClick={() => removeSplitValue(split.id)}
                  className="text-xs text-red-400 hover:text-red-300 px-1"
                >
                  ✕
                </button>
              </div>
            );
          })}
          {splitValues.length === 0 && (
            <div className="text-xs text-gray-500 text-center py-2">
              {localized.nodeEditorNoSplitValuesYet || "No split values yet"}
            </div>
          )}
        </div>
      </div>

      <button onClick={addSplitValue} className="w-full bg-blue-600 hover:bg-blue-700 text-white text-xs rounded p-1">
        + {localized.nodeEditorAddValue || "Add Value"}
      </button>

      {/* Output Handles - positioned at node edge, aligned with split values */}
      {splitValues.map((split) => {
        const handleId = split.id; // Use stable split.id instead of split.value
        const showHandle = split.enabled && split.value.trim() !== "";

        if (!showHandle) return null;

        const topPosition = handlePositions.get(split.id);
        if (topPosition === undefined) return null;

        return (
          <Handle
            key={split.id}
            type="source"
            position={Position.Right}
            id={handleId}
            className="w-3 h-3 bg-purple-500"
            data-output-type="TableSelection"
            style={{
              position: "absolute",
              right: -6,
              top: `${topPosition}px`,
            }}
          />
        );
      })}
    </div>
  );
};

/**
 * A hover-help marker. The node editor has no tooltip component, so this is a native title
 * attribute paired with a visible affordance — an invisible hover target helps nobody.
 */
const DeepCloneHelp: React.FC<{ text: string }> = ({ text }) => (
  <span
    className="ml-1 px-1 text-[10px] leading-none text-gray-300 border border-gray-500 rounded-full cursor-help select-none align-middle"
    title={text}
  >
    ?
  </span>
);

interface DeepCloneTreeRowProps {
  node: DeepCloneTreeNode;
  path: number[];
  depth: number;
  ancestorTables: string[];
  expandedPaths: Set<string>;
  onToggleExpanded: (pathKey: string) => void;
  onToggleSelected: (path: number[]) => void;
  onChangeTemplate: (path: number[], template: string) => void;
  localized: ReturnType<typeof useLocalizations>;
}

const DeepCloneTreeRow: React.FC<DeepCloneTreeRowProps> = ({
  node,
  path,
  depth,
  ancestorTables,
  expandedPaths,
  onToggleExpanded,
  onToggleSelected,
  onChangeTemplate,
  localized,
}) => {
  const pathKey = path.join(".");
  const isExpanded = expandedPaths.has(pathKey);
  const isRoot = path.length === 0;

  return (
    <div>
      <div className="flex items-center gap-1" style={{ paddingLeft: `${depth * 10}px` }}>
        <button
          onClick={() => onToggleExpanded(pathKey)}
          className="text-xs text-gray-400 hover:text-white w-3"
          title={localized.nodeEditorDeepCloneExpand || "Show referenced tables"}
        >
          {isExpanded ? "▾" : "▸"}
        </button>
        {isRoot ? (
          <span className="w-3" />
        ) : (
          <input
            type="checkbox"
            checked={node.selected}
            onChange={() => onToggleSelected(path)}
            className="w-3 h-3"
            title={localized.nodeEditorDeepCloneCloneToggle || "Clone this table too"}
          />
        )}
        <span
          className={`text-xs ${node.selected ? "text-white" : "text-gray-500"} ${
            node.direction === "reverse" ? "italic" : ""
          }`}
          title={
            node.direction === "reverse"
              ? `${node.table}.${node.linkColumn} → ${localized.nodeEditorDeepCloneReverseRef || "points back at this row"}`
              : `${node.linkColumn} → ${node.table}.${node.keyColumn}`
          }
        >
          {node.table}
          {node.keyColumn ? `.${node.keyColumn}` : ""}
        </span>
      </div>

      {isExpanded && !isRoot && node.selected && (
        <div className="flex items-center gap-1 mt-1" style={{ paddingLeft: `${(depth + 1) * 10}px` }}>
          <input
            type="text"
            value={node.nameTemplate || ""}
            onChange={(event) => onChangeTemplate(path, event.target.value)}
            placeholder={localized.nodeEditorDeepCloneNameTemplatePlaceholder || "Name template (inherits)"}
            className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
          />
          <DeepCloneHelp
            text={
              localized.nodeEditorDeepCloneRowTemplateTooltip ||
              `Key template for ${node.table} only. Leave empty to inherit the node's template above.\n\n` +
                "Same placeholders: {original}, {selfOriginal}, {variant}."
            }
          />
        </div>
      )}

      {isExpanded &&
        (node.children || []).map((child, childIndex) => (
          <DeepCloneTreeRow
            key={`${child.direction}|${child.table}|${child.linkColumn}`}
            node={child}
            path={[...path, childIndex]}
            depth={depth + 1}
            ancestorTables={[...ancestorTables, node.table]}
            expandedPaths={expandedPaths}
            onToggleExpanded={onToggleExpanded}
            onToggleSelected={onToggleSelected}
            onChangeTemplate={onChangeTemplate}
            localized={localized}
          />
        ))}
    </div>
  );
};

export const DeepCloneNode: React.FC<{ data: DeepCloneNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const DBNameToDBVersions = data.DBNameToDBVersions;
  const connectedTableName = (data.connectedTableName || "").replace(/^db\\/, "").replace(/\\.*$/, "");

  const [cloneTree, setCloneTree] = useState<DeepCloneTreeNode | undefined>(data.cloneTree);
  const [nameTemplate, setNameTemplate] = useState<string>(data.nameTemplate || "{original}{variant}");
  const [useModdersPrefix, setUseModdersPrefix] = useState<boolean>(data.useModdersPrefix !== false);
  const [generateLoc, setGenerateLoc] = useState<boolean>(data.generateLoc !== false);
  const [autoFollowReferences, setAutoFollowReferences] = useState<boolean>(data.autoFollowReferences !== false);
  // Captured from this machine's settings and saved with the flow, so a game-start run elsewhere
  // still produces the author's keys.
  const appModdersPrefix = useAppSelector((state) => state.app.moddersPrefix);
  const savedModdersPrefix = useModdersPrefix ? appModdersPrefix || "" : "";
  const [variantAxes, setVariantAxes] = useState<DeepCloneVariantAxis[]>(data.variantAxes || []);
  const [columnOverrides, setColumnOverrides] = useState<DeepCloneOverride[]>(data.columnOverrides || []);
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(new Set([""]));

  // Rebuild the root whenever the upstream table changes; keep the existing plan if it still matches.
  React.useEffect(() => {
    if (!connectedTableName) return;
    if (cloneTree && cloneTree.table === connectedTableName) return;
    setCloneTree(expandTreeNode(DBNameToDBVersions, createRootTreeNode(DBNameToDBVersions, connectedTableName)));
    setExpandedPaths(new Set([""]));
  }, [connectedTableName, DBNameToDBVersions]);

  React.useEffect(() => {
    if (data.cloneTree !== undefined && JSON.stringify(data.cloneTree) !== JSON.stringify(cloneTree)) {
      setCloneTree(data.cloneTree);
    }
  }, [data.cloneTree]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, cloneTree });
  }, [cloneTree, id]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, {
      nodeId: id,
      nameTemplate,
      useModdersPrefix,
      moddersPrefix: savedModdersPrefix,
      generateLoc,
      autoFollowReferences,
    });
  }, [nameTemplate, useModdersPrefix, savedModdersPrefix, generateLoc, autoFollowReferences, id]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, variantAxes });
  }, [variantAxes, id]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, columnOverrides });
  }, [columnOverrides, id]);

  /** Replaces the node at `path` with the result of `update`, rebuilding the spine immutably. */
  const updateNodeAtPath = (
    path: number[],
    update: (node: DeepCloneTreeNode, ancestorTables: string[]) => DeepCloneTreeNode,
  ) => {
    setCloneTree((previous) => {
      if (!previous) return previous;
      const apply = (node: DeepCloneTreeNode, remaining: number[], ancestorTables: string[]): DeepCloneTreeNode => {
        if (remaining.length === 0) return update(node, ancestorTables);
        const [childIndex, ...rest] = remaining;
        const children = [...(node.children || [])];
        if (!children[childIndex]) return node;
        children[childIndex] = apply(children[childIndex], rest, [...ancestorTables, node.table]);
        return { ...node, children };
      };
      return apply(previous, path, []);
    });
  };

  const toggleExpanded = (pathKey: string) => {
    const path = pathKey === "" ? [] : pathKey.split(".").map(Number);
    const nextExpanded = new Set(expandedPaths);
    if (nextExpanded.has(pathKey)) {
      nextExpanded.delete(pathKey);
    } else {
      nextExpanded.add(pathKey);
      // Children are only materialized on expand — the full closure is far too large to build eagerly.
      updateNodeAtPath(path, (node, ancestorTables) =>
        (node.children || []).length > 0 ? node : expandTreeNode(DBNameToDBVersions, node, ancestorTables),
      );
    }
    setExpandedPaths(nextExpanded);
  };

  const toggleSelected = (path: number[]) => {
    updateNodeAtPath(path, (node, ancestorTables) => {
      const selected = !node.selected;
      // Selecting a node immediately populates its children so it can be drilled into.
      if (selected && (node.children || []).length === 0) {
        return { ...expandTreeNode(DBNameToDBVersions, node, ancestorTables), selected };
      }
      return { ...node, selected };
    });
  };

  const changeTemplate = (path: number[], template: string) => {
    updateNodeAtPath(path, (node) => ({ ...node, nameTemplate: template || undefined }));
  };

  const selectedTables = getSelectedCloneTables(cloneTree);
  const getColumnsForTable = (tableName: string) =>
    DBNameToDBVersions?.[tableName]?.[0]?.fields.map((field) => field.name) || [];

  // The preview has to expand a range axis the same way execution does, or it would report one
  // variant for an axis that generates hundreds.
  const axisValues = (axis: DeepCloneVariantAxis) =>
    axis.kind === "range" ? expandRangeAxis(axis) : axis.values || [];
  const variantCount = variantAxes.reduce((total, axis) => total * Math.max(1, axisValues(axis).length), 1);
  const variantSuffixes = variantAxes.reduce<string[]>(
    (suffixes, axis) =>
      axisValues(axis).length === 0
        ? suffixes
        : suffixes.flatMap((suffix) =>
            axisValues(axis).map((value: { suffix: string }) => `${suffix}${value.suffix || ""}`),
          ),
    [""],
  );

  // Axes configured but no {variant} in the template means every variant lands on the same key.
  const templatesMissingVariant = variantCount > 1 ? findTemplatesMissingVariant(cloneTree, nameTemplate) : [];

  const addAxis = () => setVariantAxes([...variantAxes, { id: `axis_${Date.now()}`, values: [] }]);
  const removeAxis = (axisId: string) => setVariantAxes(variantAxes.filter((axis) => axis.id !== axisId));
  const updateAxis = (axisId: string, updates: Partial<DeepCloneVariantAxis>) =>
    setVariantAxes(variantAxes.map((axis) => (axis.id === axisId ? { ...axis, ...updates } : axis)));
  const addAxisValue = (axisId: string) => {
    const axis = variantAxes.find((candidate) => candidate.id === axisId);
    if (!axis) return;
    updateAxis(axisId, {
      values: [...(axis.values || []), { id: `value_${Date.now()}`, suffix: "", overrides: [] }],
    });
  };

  const renderOverrideEditor = (overrides: DeepCloneOverride[], onChange: (next: DeepCloneOverride[]) => void) => (
    <div className="space-y-1">
      {overrides.map((override, overrideIndex) => (
        <div key={overrideIndex} className="flex items-center gap-1">
          <select
            value={override.table}
            onChange={(event) =>
              onChange(
                overrides.map((candidate, index) =>
                  index === overrideIndex ? { ...candidate, table: event.target.value, column: "" } : candidate,
                ),
              )
            }
            className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
          >
            <option value="">{localized.nodeEditorSelectTable || "Select a table..."}</option>
            {selectedTables.map((tableName) => (
              <option key={tableName} value={tableName}>
                {tableName}
              </option>
            ))}
          </select>
          <select
            value={override.column}
            onChange={(event) =>
              onChange(
                overrides.map((candidate, index) =>
                  index === overrideIndex ? { ...candidate, column: event.target.value } : candidate,
                ),
              )
            }
            className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
          >
            <option value="">{localized.nodeEditorSelectColumnShort || "Select column..."}</option>
            {getColumnsForTable(override.table).map((columnName) => (
              <option key={columnName} value={columnName}>
                {columnName}
              </option>
            ))}
          </select>
          <input
            type="text"
            value={override.value}
            onChange={(event) =>
              onChange(
                overrides.map((candidate, index) =>
                  index === overrideIndex ? { ...candidate, value: event.target.value } : candidate,
                ),
              )
            }
            placeholder={localized.nodeEditorValuePlaceholder || "value"}
            title={
              localized.nodeEditorDeepCloneOverrideValueTooltip ||
              "A literal value, or on a numeric column an expression in x, the cell's original value: x*2, x+10, 1.5*x.\n\n" +
                "Flow options work too, on their own ({{myOption}}) or inside an expression ({{myOption}}*x).\n\n" +
                "Also accepts {original}, {selfOriginal} and {variant}."
            }
            className="w-24 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
          />
          <button
            onClick={() => onChange(overrides.filter((_, index) => index !== overrideIndex))}
            className="text-xs text-red-400 hover:text-red-300"
          >
            ✕
          </button>
        </div>
      ))}
      <button
        onClick={() => onChange([...overrides, { table: selectedTables[0] || "", column: "", value: "" }])}
        className="text-xs text-blue-400 hover:text-blue-300"
      >
        + {localized.nodeEditorDeepCloneAddOverride || "Add override"}
      </button>
    </div>
  );

  return (
    <div className="bg-gray-700 border-2 border-purple-500 rounded-lg p-4 min-w-[340px] max-w-[440px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">{localized.nodeEditorDeepCloneTitle || "Deep Clone"}</div>

      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorDeepCloneNameTemplateLabel || "New key template:"}
          <DeepCloneHelp
            text={
              localized.nodeEditorDeepCloneNameTemplateTooltip ||
              "The key given to every cloned row, in every cloned table.\n\n" +
                "{original} - the key of the row you are cloning, the same value in every table\n" +
                "{selfOriginal} - this table's own original key\n" +
                "{variant} - the variant suffix, empty when there are no axes\n\n" +
                "Example: my_new_unit{variant} gives main_units_tables and land_units_tables the same new key, so they stay linked.\n" +
                "Use {selfOriginal}_clone{variant} instead to keep each table's own naming.\n\n" +
                "Include {variant} whenever you use variant axes, or every variant produces the same key."
            }
          />
        </label>
        <input
          type="text"
          value={nameTemplate}
          onChange={(event) => setNameTemplate(event.target.value)}
          placeholder="{original}{variant}"
          className="w-full p-1 text-xs bg-gray-800 text-white border border-gray-600 rounded"
        />
        <div className="text-xs text-gray-500 mt-1">
          {localized.nodeEditorDeepCloneNameTemplateHelp ||
            "{original} = source key, {selfOriginal} = this table's key, {variant} = variant suffix"}
        </div>
        <label className="flex items-center gap-2 cursor-pointer mt-1">
          <input
            type="checkbox"
            checked={useModdersPrefix}
            onChange={(event) => setUseModdersPrefix(event.target.checked)}
            className="w-3 h-3"
          />
          <span className="text-xs text-white">
            {localized.nodeEditorDeepCloneUseModdersPrefix || "Prepend modders prefix"}
          </span>
          <DeepCloneHelp
            text={
              localized.nodeEditorDeepCloneUseModdersPrefixTooltip ||
              "Prepends the modders prefix from your app settings to every new key, so your keys cannot collide with another mod's.\n\n" +
                "Skipped for a key that already starts with the prefix, so it is never applied twice."
            }
          />
        </label>
        {useModdersPrefix && !savedModdersPrefix && (
          <div className="text-xs text-amber-400 mt-1 border border-amber-500 rounded p-1">
            {localized.nodeEditorDeepCloneMissingPrefixWarning ||
              "Set a modders prefix in the app options, or untick this. The flow will fail to run without one."}
          </div>
        )}
      </div>

      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorDeepCloneTreeLabel || "Tables to clone:"}
          <DeepCloneHelp
            text={
              localized.nodeEditorDeepCloneTreeTooltip ||
              "Every table reachable from the input table by a schema reference.\n\n" +
                "Checked - the referenced row is cloned too, and the clone points at the new copy.\n" +
                "Unchecked - the reference is left alone, so the clone keeps pointing at the original shared row (what you usually want for things like unit_castes_tables).\n\n" +
                "Upright rows are forward references: a column of this table points at them.\n" +
                "Italic rows are reverse references: they point back at this table.\n\n" +
                "Foreign keys between cloned rows are rewritten for you. Expand a checked row to give that table its own key template."
            }
          />
        </label>
        <div
          className="max-h-48 overflow-y-auto bg-gray-800 border border-gray-600 rounded p-2 scrollable-node-content"
          onWheel={stopWheelPropagation}
        >
          {!cloneTree ? (
            <div className="text-xs text-gray-500">
              {localized.nodeEditorDeepCloneNoTable || "Connect a table selection to start"}
            </div>
          ) : (
            <DeepCloneTreeRow
              node={cloneTree}
              path={[]}
              depth={0}
              ancestorTables={[]}
              expandedPaths={expandedPaths}
              onToggleExpanded={toggleExpanded}
              onToggleSelected={toggleSelected}
              onChangeTemplate={changeTemplate}
              localized={localized}
            />
          )}
        </div>
      </div>

      <div className="mb-3">
        <div className="flex items-center justify-between mb-2">
          <label className="text-xs text-gray-300">
            {localized.nodeEditorDeepCloneVariantAxesLabel || "Variant axes:"}
            <DeepCloneHelp
              text={
                localized.nodeEditorDeepCloneVariantAxesTooltip ||
                "Each axis is one dimension of variation. The variants produced are the cross product of all axes, with the suffixes joined in axis order.\n\n" +
                  'axis "shield": _shielded, _unshielded\n' +
                  'axis "tier":   _t1, _t2\n' +
                  "= 4 variants: _shielded_t1, _shielded_t2, _unshielded_t1, _unshielded_t2\n\n" +
                  "Every variant is a full clone of the whole checked tree, so 4 variants means 4 new rows in each cloned table, each properly cross-linked to its own copies.\n\n" +
                  "A value's overrides apply to that variant only and can target any checked table, which is how one axis sets land_units_tables.shield while another sets main_units_tables cost.\n\n" +
                  "No axes means one plain clone. Limit is 256 variants."
              }
            />
          </label>
          <button onClick={addAxis} className="text-xs bg-purple-600 hover:bg-purple-700 text-white px-2 py-1 rounded">
            + {localized.add || "Add"}
          </button>
        </div>

        <div className="space-y-2 max-h-64 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
          {variantAxes.map((axis, axisIndex) => (
            <div key={axis.id} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center gap-1 mb-2">
                <span className="flex-1 text-xs text-gray-400">
                  {localized.nodeEditorDeepCloneAxisLabel || "Axis"} {axisIndex + 1}
                </span>
                <select
                  value={axis.kind || "list"}
                  onChange={(event) => {
                    const kind = event.target.value as DeepCloneVariantAxis["kind"];
                    if (kind !== "range") {
                      updateAxis(axis.id, { kind });
                      return;
                    }
                    // Write the defaults the fields display, and carry the list's overrides across so
                    // switching does not silently drop them.
                    updateAxis(axis.id, {
                      kind,
                      rangeStart: axis.rangeStart ?? "1",
                      rangeSuffix: axis.rangeSuffix ?? "_{n}",
                      rangeOverrides:
                        axis.rangeOverrides && axis.rangeOverrides.length > 0
                          ? axis.rangeOverrides
                          : (axis.values || []).flatMap((value) => value.overrides || []),
                    });
                  }}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                  title={
                    localized.nodeEditorDeepCloneAxisKindTooltip ||
                    "A list axis has the variants you type out. A range axis generates them from a counter, which is how you make hundreds of numbered clones without typing every suffix."
                  }
                >
                  <option value="list">{localized.nodeEditorDeepCloneAxisKindList || "list"}</option>
                  <option value="range">{localized.nodeEditorDeepCloneAxisKindRange || "range"}</option>
                </select>
                <button onClick={() => removeAxis(axis.id)} className="text-xs text-red-400 hover:text-red-300">
                  ✕
                </button>
              </div>

              {axis.kind === "range" && (
                <div className="mb-2 pl-2 border-l border-gray-600">
                  <div className="flex items-center gap-1 mb-1">
                    <input
                      type="text"
                      value={axis.rangeStart ?? ""}
                      onChange={(event) => updateAxis(axis.id, { rangeStart: event.target.value })}
                      placeholder={localized.nodeEditorDeepCloneRangeFrom || "from"}
                      className="w-14 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                    <input
                      type="text"
                      value={axis.rangeEnd ?? ""}
                      onChange={(event) => updateAxis(axis.id, { rangeEnd: event.target.value })}
                      placeholder={localized.nodeEditorDeepCloneRangeTo || "to"}
                      className="w-14 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                    <input
                      type="text"
                      value={axis.rangeStep ?? ""}
                      onChange={(event) => updateAxis(axis.id, { rangeStep: event.target.value })}
                      placeholder={localized.nodeEditorDeepCloneRangeStep || "step"}
                      className="w-14 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                    <input
                      type="text"
                      value={axis.rangeSuffix ?? ""}
                      onChange={(event) => updateAxis(axis.id, { rangeSuffix: event.target.value })}
                      placeholder="_{n}"
                      className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                    />
                  </div>
                  <div className="text-xs text-gray-500 mb-1">
                    {localized.nodeEditorDeepCloneRangeHelp || "{n} is the counter. Bounds accept flow options."}
                  </div>
                  {renderOverrideEditor(axis.rangeOverrides || [], (next) =>
                    updateAxis(axis.id, { rangeOverrides: next }),
                  )}
                </div>
              )}

              {axis.kind !== "range" &&
                (axis.values || []).map((value) => (
                  <div key={value.id} className="mb-2 pl-2 border-l border-gray-600">
                    <div className="flex items-center gap-1 mb-1">
                      <input
                        type="text"
                        value={value.suffix}
                        onChange={(event) =>
                          updateAxis(axis.id, {
                            values: axis.values.map((candidate) =>
                              candidate.id === value.id ? { ...candidate, suffix: event.target.value } : candidate,
                            ),
                          })
                        }
                        placeholder={localized.nodeEditorDeepCloneSuffixPlaceholder || "_suffix"}
                        title={
                          localized.nodeEditorDeepCloneSuffixTooltip ||
                          "Substituted into {variant} for this variant, and joined with the other axes' suffixes.\n\n" +
                            "The overrides below it apply to this variant only."
                        }
                        className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                      />
                      <button
                        onClick={() =>
                          updateAxis(axis.id, {
                            values: axis.values.filter((candidate) => candidate.id !== value.id),
                          })
                        }
                        className="text-xs text-red-400 hover:text-red-300"
                      >
                        ✕
                      </button>
                    </div>
                    {renderOverrideEditor(value.overrides || [], (next) =>
                      updateAxis(axis.id, {
                        values: axis.values.map((candidate) =>
                          candidate.id === value.id ? { ...candidate, overrides: next } : candidate,
                        ),
                      }),
                    )}
                  </div>
                ))}

              {axis.kind !== "range" && (
                <button onClick={() => addAxisValue(axis.id)} className="text-xs text-blue-400 hover:text-blue-300">
                  + {localized.nodeEditorDeepCloneAddVariant || "Add variant"}
                </button>
              )}
            </div>
          ))}
        </div>

        {variantAxes.length > 0 && (
          <div className="text-xs text-gray-400 mt-1">
            {variantCount} {localized.nodeEditorDeepCloneVariantsLabel || "variants"}:{" "}
            {variantSuffixes.slice(0, 4).join(", ")}
            {variantSuffixes.length > 4 ? ", …" : ""}
          </div>
        )}

        {templatesMissingVariant.length > 0 && (
          <div className="text-xs text-amber-400 mt-1 border border-amber-500 rounded p-1">
            {localized.nodeEditorDeepCloneMissingVariantWarning ||
              "Add {variant} to the key template, or every variant produces the same key:"}{" "}
            {templatesMissingVariant.join(", ")}
          </div>
        )}
      </div>

      <div className="mb-3">
        <label className="text-xs text-gray-300 block mb-1">
          {localized.nodeEditorDeepCloneOverridesLabel || "Column overrides (all variants):"}
          <DeepCloneHelp
            text={
              localized.nodeEditorDeepCloneOverridesTooltip ||
              "Forces a column to a fixed value on every cloned row of the chosen table, for every variant.\n\n" +
                "Use this for a value that is the same across the whole clone. Put a value that differs per variant on a variant axis instead - a variant's own override wins over one set here.\n\n" +
                "On a numeric column the value can be an expression in x, the cell's original value - x*2, x+10, 1.5*x. Flow options work on their own ({{myOption}}) or inside an expression ({{myOption}}*x).\n\n" +
                "The table list shows only tables you have checked above. Values also accept {original}, {variant}, and {selfOriginal} (this column's original value)."
            }
          />
        </label>
        {renderOverrideEditor(columnOverrides, setColumnOverrides)}
      </div>

      <label className="flex items-center gap-2 cursor-pointer mb-2">
        <input
          type="checkbox"
          checked={autoFollowReferences}
          onChange={(event) => setAutoFollowReferences(event.target.checked)}
          className="w-3 h-3"
        />
        <span className="text-xs text-white">
          {localized.nodeEditorDeepCloneAutoFollow || "Also clone rows that reference the new keys"}
        </span>
        <DeepCloneHelp
          text={
            localized.nodeEditorDeepCloneAutoFollowTooltip ||
            "After the clone, every table that references a key you renamed is checked for rows pointing at the original key, and each of those rows is copied with the reference re-pointed at the new key.\n\n" +
              "Cloning main_units_tables key xxx this way also copies the rows in the junction tables that mention xxx, so the new unit is recruitable, grouped and permitted exactly like the original.\n\n" +
              'This covers the whole tree above, checked or not: checking a table means "clone it and give it a new key", while auto-follow repoints everything else that pointed at what you renamed. Copied rows keep their own key; only the reference changes.\n\n' +
              "Turn this off to emit only the tables you checked."
          }
        />
      </label>

      <label className="flex items-center gap-2 cursor-pointer mb-2">
        <input
          type="checkbox"
          checked={generateLoc}
          onChange={(event) => setGenerateLoc(event.target.checked)}
          className="w-3 h-3"
        />
        <span className="text-xs text-white">
          {localized.nodeEditorDeepCloneGenerateLoc || "Generate localisation entries"}
        </span>
        <DeepCloneHelp
          text={
            localized.nodeEditorDeepCloneGenerateLocTooltip ||
            "Adds a text\\db\\*.loc file to the output for every cloned row of a table that has localised fields, copying the original row's English text.\n\n" +
              "Without this your cloned units show their raw keys in game instead of a name."
          }
        />
      </label>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const ConditionalBranchNode: React.FC<{ data: ConditionalBranchNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const flowOptions = useFlowOptions();
  const [selectedFlowOptionId, setSelectedFlowOptionId] = useState<string>(data.selectedFlowOptionId || "");

  // A checkbox gives two branches, a radio one per choice; the other option types cannot decide one.
  const branchableOptions = flowOptions.filter((option) => option.type === "checkbox" || option.type === "radio");
  const selectedOption = branchableOptions.find((option) => option.id === selectedFlowOptionId);
  const radioChoices = selectedOption?.type === "radio" ? selectedOption.choices || [] : [];
  const updateNodeInternals = useUpdateNodeInternals();

  // React Flow caches a node's handles, so it has to be told when their number changes.
  React.useEffect(() => {
    updateNodeInternals(id);
  }, [id, radioChoices.length, selectedOption?.type, updateNodeInternals]);

  React.useEffect(() => {
    if (data.selectedFlowOptionId !== undefined && data.selectedFlowOptionId !== selectedFlowOptionId) {
      setSelectedFlowOptionId(data.selectedFlowOptionId);
    }
  }, [data.selectedFlowOptionId]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, selectedFlowOptionId });
  }, [selectedFlowOptionId, id]);

  return (
    <div className="bg-gray-700 border-2 border-teal-500 rounded-lg p-4 min-w-[260px] max-w-[340px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">
        {localized.nodeEditorConditionalBranchTitle || "Conditional Branch"}
      </div>

      <label className="text-xs text-gray-300 block mb-1">
        {localized.nodeEditorConditionalBranchOptionLabel || "Checkbox option:"}
      </label>
      <select
        value={selectedFlowOptionId}
        onChange={(event) => setSelectedFlowOptionId(event.target.value)}
        className="w-full p-1 text-xs bg-gray-800 text-white border border-gray-600 rounded"
      >
        <option value="">{localized.nodeEditorConditionalBranchSelectOption || "Select a checkbox option..."}</option>
        {branchableOptions.map((option) => (
          <option key={option.id} value={option.id}>
            {option.name} ({option.id})
          </option>
        ))}
      </select>

      {branchableOptions.length === 0 && (
        <div className="text-xs text-amber-400 mt-1 border border-amber-500 rounded p-1">
          {localized.nodeEditorConditionalBranchNoOptions ||
            "This flow has no checkbox or radio options. Add one in Flow Options first."}
        </div>
      )}
      {branchableOptions.length > 0 && selectedFlowOptionId && !selectedOption && (
        <div className="text-xs text-amber-400 mt-1 border border-amber-500 rounded p-1">
          {localized.nodeEditorConditionalBranchMissingOption ||
            "The selected option no longer exists; the false branch will run."}
        </div>
      )}

      {/*
        Each handle is rendered inside its own label row and centred on it, so the dot always lines
        up with the text. Absolute offsets from the node edge drift as soon as a warning or a longer
        option name changes the node's height.
      */}
      <div className="mt-3 text-xs">
        {selectedOption?.type === "radio"
          ? radioChoices.map((choice) => (
              <div key={choice.id} className="relative flex items-center justify-end h-6">
                <span className="text-teal-300 truncate" title={choice.id}>
                  {choice.label || choice.id}
                </span>
                <Handle
                  id={`output-choice-${choice.id}`}
                  type="source"
                  position={Position.Right}
                  className="w-3 h-3 bg-teal-400"
                  data-output-type="TableSelection"
                  style={{ top: "50%", right: -22, transform: "translateY(-50%)" }}
                />
              </div>
            ))
          : [
              <div key="true" className="relative flex items-center justify-end h-6">
                <span className="text-green-400">{localized.nodeEditorConditionalBranchChecked || "checked"}</span>
                <Handle
                  id="output-true"
                  type="source"
                  position={Position.Right}
                  className="w-3 h-3 bg-green-500"
                  data-output-type="TableSelection"
                  style={{ top: "50%", right: -22, transform: "translateY(-50%)" }}
                />
              </div>,
              <div key="false" className="relative flex items-center justify-end h-6">
                <span className="text-red-400">{localized.nodeEditorConditionalBranchUnchecked || "unchecked"}</span>
                <Handle
                  id="output-false"
                  type="source"
                  position={Position.Right}
                  className="w-3 h-3 bg-red-500"
                  data-output-type="TableSelection"
                  style={{ top: "50%", right: -22, transform: "translateY(-50%)" }}
                />
              </div>,
            ]}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorConditionalBranchHelp ||
          "Only the matching branch runs; nodes on the other branch are skipped entirely."}
      </div>
    </div>
  );
};

export const RemoveTablesNode: React.FC<{ data: RemoveTablesNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [tablesToRemove, setTablesToRemove] = useState<string[]>(data.tablesToRemove || []);
  const [draftTable, setDraftTable] = useState("");
  const tableNames = data.tableNames || [];
  const datalistId = `remove-tables-${id}`;

  React.useEffect(() => {
    if (data.tablesToRemove !== undefined && JSON.stringify(data.tablesToRemove) !== JSON.stringify(tablesToRemove)) {
      setTablesToRemove(data.tablesToRemove);
    }
  }, [data.tablesToRemove]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, { nodeId: id, tablesToRemove });
  }, [tablesToRemove, id]);

  const addTable = () => {
    const tableName = draftTable.trim();
    if (!tableName || tablesToRemove.includes(tableName)) return;
    setTablesToRemove([...tablesToRemove, tableName]);
    setDraftTable("");
  };

  return (
    <div className="bg-gray-700 border-2 border-rose-500 rounded-lg p-4 min-w-[300px] max-w-[380px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="text-sm font-bold text-white mb-3">
        {localized.nodeEditorRemoveTablesTitle || "Remove Tables"}
      </div>

      <label className="text-xs text-gray-300 block mb-1">
        {localized.nodeEditorRemoveTablesLabel || "Tables to remove:"}
      </label>

      <div className="flex items-center gap-1 mb-2">
        {/* A free-text box with schema autocomplete: the input can also carry entries that are not
            schema tables, such as a generated loc or a copied art file. */}
        <input
          type="text"
          list={datalistId}
          value={draftTable}
          onChange={(event) => setDraftTable(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              addTable();
            }
          }}
          placeholder={localized.nodeEditorRemoveTablesPlaceholder || "Table name..."}
          className="flex-1 p-1 text-xs bg-gray-800 text-white border border-gray-600 rounded"
        />
        <datalist id={datalistId}>
          {tableNames.map((tableName) => (
            <option key={tableName} value={tableName} />
          ))}
        </datalist>
        <button onClick={addTable} className="text-xs bg-rose-600 hover:bg-rose-700 text-white px-2 py-1 rounded">
          + {localized.add || "Add"}
        </button>
      </div>

      <div
        className="max-h-40 overflow-y-auto bg-gray-800 border border-gray-600 rounded p-2 scrollable-node-content"
        onWheel={stopWheelPropagation}
      >
        {tablesToRemove.length === 0 ? (
          <div className="text-xs text-gray-500">
            {localized.nodeEditorRemoveTablesEmpty || "Nothing removed; input passes through"}
          </div>
        ) : (
          tablesToRemove.map((tableName) => (
            <div key={tableName} className="flex items-center justify-between gap-1 mb-1">
              <span className="text-xs text-white truncate" title={tableName}>
                {tableName}
              </span>
              <button
                onClick={() => setTablesToRemove(tablesToRemove.filter((name) => name !== tableName))}
                className="text-xs text-red-400 hover:text-red-300"
              >
                ✕
              </button>
            </div>
          ))
        )}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const EditLocTextNode: React.FC<{ data: EditLocTextNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [locRules, setLocRules] = useState<LocTextRule[]>(data.locRules || []);
  const datalistId = `loc-prefixes-${id}`;
  const locKeyPrefixes = data.locKeyPrefixes || [];

  React.useEffect(() => {
    if (data.locRules !== undefined && JSON.stringify(data.locRules) !== JSON.stringify(locRules)) {
      setLocRules(data.locRules);
    }
  }, [data.locRules]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, {
      nodeId: id,
      locRules: locRules as unknown as Record<string, unknown>[],
    });
  }, [locRules, id]);

  const addRule = () => setLocRules([...locRules, { id: `loc_${Date.now()}`, keyPrefix: "", append: "" }]);
  const updateRule = (ruleId: string, updates: Partial<LocTextRule>) =>
    setLocRules(locRules.map((rule) => (rule.id === ruleId ? { ...rule, ...updates } : rule)));

  return (
    <div className="bg-gray-700 border-2 border-amber-500 rounded-lg p-4 min-w-[320px] max-w-[400px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-orange-500"
        data-input-type="TableSelection"
      />

      <div className="flex items-center justify-between mb-3">
        <div className="text-sm font-bold text-white">
          {localized.nodeEditorEditLocTextTitle || "Edit Loc Text"}
          <DeepCloneHelp
            text={
              localized.nodeEditorEditLocTextTooltip ||
              "Changes the text of localisation rows whose key starts with a prefix.\n\n" +
                "A generated loc key reads <table>_<localised field>_<the row's new key>. Only the prefix is known while authoring - the rest depends on which rows the run actually clones - so rules match on that prefix.\n\n" +
                "Every matching rule is applied in order. Rows and tables that match nothing pass through untouched, which is normal: whether a table produces locs at all depends on the run."
            }
          />
        </div>
        <button onClick={addRule} className="text-xs bg-amber-600 hover:bg-amber-700 text-white px-2 py-1 rounded">
          + {localized.add || "Add"}
        </button>
      </div>

      <div className="space-y-2 max-h-72 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
        {locRules.length === 0 ? (
          <div className="text-xs text-gray-500">
            {localized.nodeEditorEditLocTextEmpty || "No rules; localisation passes through unchanged"}
          </div>
        ) : (
          locRules.map((rule) => (
            <div key={rule.id} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center justify-between mb-1">
                <span className="text-xs text-gray-400">
                  {localized.nodeEditorEditLocTextKeyPrefix || "key starts with"}
                </span>
                <button
                  onClick={() => setLocRules(locRules.filter((candidate) => candidate.id !== rule.id))}
                  className="text-xs text-red-400 hover:text-red-300"
                >
                  ✕
                </button>
              </div>

              <input
                type="text"
                list={datalistId}
                value={rule.keyPrefix}
                onChange={(event) => updateRule(rule.id, { keyPrefix: event.target.value })}
                placeholder={localized.nodeEditorEditLocTextPrefixPlaceholder || "land_units_onscreen_name_"}
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1"
              />

              <div className="grid grid-cols-2 gap-1">
                <input
                  type="text"
                  value={rule.prepend || ""}
                  onChange={(event) => updateRule(rule.id, { prepend: event.target.value })}
                  placeholder={localized.nodeEditorEditLocTextPrepend || "prepend..."}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                />
                <input
                  type="text"
                  value={rule.append || ""}
                  onChange={(event) => updateRule(rule.id, { append: event.target.value })}
                  placeholder={localized.nodeEditorEditLocTextAppend || "append..."}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                />
                <input
                  type="text"
                  value={rule.find || ""}
                  onChange={(event) => updateRule(rule.id, { find: event.target.value })}
                  placeholder={localized.nodeEditorEditLocTextFind || "find..."}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                />
                <input
                  type="text"
                  value={rule.replaceWith || ""}
                  onChange={(event) => updateRule(rule.id, { replaceWith: event.target.value })}
                  placeholder={localized.nodeEditorEditLocTextReplaceWith || "replace with..."}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                />
              </div>
            </div>
          ))
        )}
      </div>

      <datalist id={datalistId}>
        {locKeyPrefixes.map((prefix) => (
          <option key={prefix} value={prefix} />
        ))}
      </datalist>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

export const EditTextFileNode: React.FC<{ data: EditTextFileNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [rules, setRules] = useState<TextFileEditRuleData[]>(data.textFileRules || []);

  React.useEffect(() => {
    if (data.textFileRules !== undefined && JSON.stringify(data.textFileRules) !== JSON.stringify(rules)) {
      setRules(data.textFileRules);
    }
  }, [data.textFileRules]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, {
      nodeId: id,
      textFileRules: rules as unknown as Record<string, unknown>[],
    });
  }, [rules, id]);

  const addRule = () =>
    setRules([
      ...rules,
      {
        id: `edit_${Date.now()}`,
        targetMatch: "name",
        target: "",
        mode: "text",
        selector: "",
        operation: "replace",
        value: "",
      },
    ]);
  const updateRule = (ruleId: string, updates: Partial<TextFileEditRuleData>) =>
    setRules(rules.map((rule) => (rule.id === ruleId ? { ...rule, ...updates } : rule)));

  type SkipCondition = NonNullable<TextFileEditRuleData["skipConditions"]>[number];
  const displayedSkipConditions = (rule: TextFileEditRuleData): SkipCondition[] =>
    rule.skipConditions && rule.skipConditions.length > 0
      ? rule.skipConditions
      : [{ id: `skip_${rule.id}_0`, value: rule.skipIfContains || "" }];
  const updateSkipConditions = (rule: TextFileEditRuleData, skipConditions: SkipCondition[]) =>
    updateRule(rule.id, { skipConditions, skipIfContains: "" });
  const skipGroupIndex = (conditions: SkipCondition[], conditionIndex: number) =>
    conditions.slice(1, conditionIndex + 1).filter((condition) => condition.operator === "or").length;
  const skipGroupBorderClasses = ["border-cyan-500", "border-fuchsia-500", "border-amber-500"];

  const selectorPlaceholder = (mode: TextFileEditRuleData["mode"], operation: TextFileEditRuleData["operation"]) =>
    operation === "regexReplace"
      ? localized.nodeEditorEditTextFileRegexPlaceholder || "regex with (capture groups)..."
      : mode === "xml"
        ? 'SLOT[name="head"] MESH'
        : mode === "lua"
          ? "function my_mod.setup"
          : localized.nodeEditorEditTextFileFindPlaceholder || "text to find...";

  // Each way of matching wants a different shape of input, so show what one looks like.
  const targetPlaceholder = (targetMatch: TextFileEditRuleData["targetMatch"]) =>
    targetMatch === "name"
      ? localized.nodeEditorEditTextFileTargetNamePlaceholder || "unit_card.twui.xml"
      : targetMatch === "path"
        ? localized.nodeEditorEditTextFileTargetPathPlaceholder || "ui/campaign ui/objectives.twui.xml"
        : targetMatch === "regex"
          ? localized.nodeEditorEditTextFileTargetRegexPlaceholder || "ui\\.*\\.twui\\.xml$"
          : "";

  return (
    <div className="bg-gray-700 border-2 border-sky-500 rounded-lg p-4 min-w-[340px] max-w-[420px]">
      <Handle
        type="target"
        position={Position.Left}
        className="w-3 h-3 bg-blue-500"
        data-input-type="PackFiles,TableSelection"
      />

      <div className="flex items-center justify-between mb-3">
        <div className="text-sm font-bold text-white">
          {localized.nodeEditorEditTextFileTitle || "Edit Text File"}
          <DeepCloneHelp
            text={
              localized.nodeEditorEditTextFileTooltip ||
              "Edits lua scripts and xml files (variantmeshdefinition, twui) inside the input packs.\n\n" +
                'XML rules use a CSS selector - SLOT[name="head"] MESH - which targets elements structurally instead of matching raw text. Only the matched span is rewritten, so the rest of the file stays byte-identical.\n\n' +
                "The edited file goes into the output pack at its original path, and the output pack loads after every mod, so it wins over the pack the file came from. When two enabled mods carry the same file the higher-priority one is edited - the copy the game would have loaded.\n\n" +
                'Lua rules take "function name" to find a declaration, or any other text to match literally. Regex replace applies a JavaScript regular expression globally and supports replacement references such as $1 and $<name>.\n\n' +
                "Chain another Edit Text File node after this one and choose previous output to apply a rule directly to every file the earlier node produced. Name, path and regex can narrow that previous output instead.\n\n" +
                "Insert between takes two snippets and puts the text in the gap between them, pairing each opening snippet with the first closing one after it.\n\n" +
                "Skip conditions leave a file alone when their expression is true. AND binds more tightly than OR; conditions in the same AND group share a border color.\n\n" +
                "Formatting runs after the rules. Auto-indent touches inserted XML fragments only. Pretty XML and compact XML reserialize the whole selected document and can normalize quotes, empty tags and whitespace.\n\n" +
                "Ignore this flow's pack excludes the mod containing the flow before resolving which pack supplies a target file. It does not discard files explicitly passed in from a previous node.\n\n" +
                "A rule that matches nothing is reported when you run the flow yourself. On the unattended run at game start it stays quiet unless you tick required, since a flow spanning many packs will have rules that do not apply to each one."
            }
          />
        </div>
        <button onClick={addRule} className="text-xs bg-sky-600 hover:bg-sky-700 text-white px-2 py-1 rounded">
          + {localized.add || "Add"}
        </button>
      </div>

      <div className="flex items-center gap-2 mb-2">
        <span className="text-xs text-gray-400">{localized.nodeEditorEditTextFileFormatter || "formatter"}</span>
        <select
          value={data.textFileFormatter || "none"}
          onChange={(event) =>
            dispatchNodeDataUpdate(data, {
              nodeId: id,
              textFileFormatter: event.target.value as NonNullable<EditTextFileNodeData["textFileFormatter"]>,
            })
          }
          className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
          title="Runs once after all edit rules"
        >
          <option value="none">{localized.nodeEditorEditTextFileFormatterNone || "none"}</option>
          <option value="autoIndent">
            {localized.nodeEditorEditTextFileFormatterAutoIndent || "auto-indent inserted XML"}
          </option>
          <option value="prettyXml">{localized.nodeEditorEditTextFileFormatterPrettyXml || "pretty XML"}</option>
          <option value="compactXml">{localized.nodeEditorEditTextFileFormatterCompactXml || "compact XML"}</option>
        </select>
      </div>

      <label
        className="flex items-center gap-2 mb-2 cursor-pointer"
        title="When several packs contain the target path, exclude the pack that contains this flow before choosing the winning source. Chained file output is not filtered."
      >
        <input
          type="checkbox"
          checked={data.ignoreFlowSourcePack === true}
          onChange={(event) =>
            dispatchNodeDataUpdate(data, {
              nodeId: id,
              ignoreFlowSourcePack: event.target.checked,
            })
          }
          className="w-3 h-3"
        />
        <span className="text-xs text-gray-300">
          {localized.nodeEditorEditTextFileIgnoreFlowPack || "ignore this flow's pack as a file source"}
        </span>
      </label>

      <div className="space-y-2 max-h-96 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
        {rules.length === 0 ? (
          <div className="text-xs text-gray-500">
            {localized.nodeEditorEditTextFileEmpty || "No rules; files pass through unchanged"}
          </div>
        ) : (
          rules.map((rule) => (
            <div key={rule.id} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center gap-1 mb-1">
                <select
                  value={rule.targetMatch}
                  onChange={(event) =>
                    updateRule(rule.id, {
                      targetMatch: event.target.value as TextFileEditRuleData["targetMatch"],
                    })
                  }
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                >
                  <option value="name">{localized.nodeEditorEditTextFileByName || "name"}</option>
                  <option value="path">{localized.nodeEditorEditTextFileByPath || "path"}</option>
                  <option value="regex">{localized.nodeEditorEditTextFileByRegex || "regex"}</option>
                  {(data.inputType === "TableSelection" || rule.targetMatch === "input") && (
                    <option value="input" disabled={data.inputType !== "TableSelection"}>
                      {localized.nodeEditorEditTextFilePreviousOutput || "previous output"}
                    </option>
                  )}
                </select>
                {rule.targetMatch !== "input" && (
                  <input
                    type="text"
                    value={rule.target}
                    onChange={(event) => updateRule(rule.id, { target: event.target.value })}
                    placeholder={targetPlaceholder(rule.targetMatch)}
                    className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                  />
                )}
                <button
                  onClick={() => setRules(rules.filter((candidate) => candidate.id !== rule.id))}
                  className="text-xs text-red-400 hover:text-red-300"
                >
                  ✕
                </button>
              </div>

              {targetHasPathButMatchesName(rule.targetMatch, rule.target) && (
                <div className="text-xs text-amber-400 mb-1">
                  {localized.nodeEditorTargetNameHasPath ||
                    "Matching by name compares only the file name, so a path never matches. Switch to path or drop the folders."}
                </div>
              )}

              <div className="flex items-center gap-1 mb-1">
                <select
                  value={rule.mode}
                  onChange={(event) => {
                    const mode = event.target.value as TextFileEditRuleData["mode"];
                    updateRule(rule.id, {
                      mode,
                      ...(mode === "xml" && rule.operation === "regexReplace" ? { operation: "replace" } : {}),
                    });
                  }}
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                >
                  <option value="text">{localized.nodeEditorEditTextFileModeText || "plain text"}</option>
                  <option value="xml">{localized.nodeEditorEditTextFileModeXml || "xml selector"}</option>
                  <option value="lua">{localized.nodeEditorEditTextFileModeLua || "lua"}</option>
                </select>
                <select
                  value={rule.operation}
                  onChange={(event) =>
                    updateRule(rule.id, {
                      operation: event.target.value as TextFileEditRuleData["operation"],
                    })
                  }
                  className="flex-1 p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                >
                  <option value="replace">{localized.nodeEditorEditTextFileReplace || "replace"}</option>
                  {rule.mode !== "xml" && (
                    <option value="regexReplace">
                      {localized.nodeEditorEditTextFileRegexReplace || "regex replace"}
                    </option>
                  )}
                  <option value="insertBefore">
                    {localized.nodeEditorEditTextFileInsertBefore || "insert before"}
                  </option>
                  <option value="insertAfter">{localized.nodeEditorEditTextFileInsertAfter || "insert after"}</option>
                  {rule.mode !== "xml" && (
                    <option value="insertBetween">
                      {localized.nodeEditorEditTextFileInsertBetween || "insert between"}
                    </option>
                  )}
                  <option value="delete">{localized.nodeEditorEditTextFileDelete || "delete"}</option>
                  {rule.mode === "xml" && (
                    <option value="setAttribute">
                      {localized.nodeEditorEditTextFileSetAttribute || "set attribute"}
                    </option>
                  )}
                </select>
              </div>

              <input
                type="text"
                value={rule.selector}
                onChange={(event) => updateRule(rule.id, { selector: event.target.value })}
                placeholder={selectorPlaceholder(rule.mode, rule.operation)}
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1 font-mono"
              />

              {rule.operation === "insertBetween" && (
                <input
                  type="text"
                  value={rule.selectorEnd || ""}
                  onChange={(event) => updateRule(rule.id, { selectorEnd: event.target.value })}
                  placeholder={localized.nodeEditorEditTextFileSelectorEndPlaceholder || "...and before this text"}
                  className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1 font-mono"
                />
              )}

              {rule.operation === "setAttribute" && (
                <input
                  type="text"
                  value={rule.attributeName || ""}
                  onChange={(event) => updateRule(rule.id, { attributeName: event.target.value })}
                  placeholder={localized.nodeEditorEditTextFileAttributePlaceholder || "attribute name..."}
                  className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1"
                />
              )}

              {rule.operation !== "delete" && (
                <textarea
                  value={rule.value || ""}
                  onChange={(event) => updateRule(rule.id, { value: event.target.value })}
                  placeholder={
                    rule.operation === "regexReplace"
                      ? localized.nodeEditorEditTextFileRegexValuePlaceholder || "new text using $1 or $<name>..."
                      : localized.nodeEditorEditTextFileValuePlaceholder || "new text..."
                  }
                  rows={2}
                  className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1 font-mono"
                />
              )}

              <div className="mb-1">
                <div className="flex items-center justify-between mb-1">
                  <span
                    className="text-xs text-gray-400"
                    title="AND is evaluated before OR. Matching the full expression skips this rule."
                  >
                    {localized.nodeEditorEditTextFileSkipConditions || "skip if contains"}
                  </span>
                  <button
                    onClick={() => {
                      const conditions = displayedSkipConditions(rule);
                      updateSkipConditions(rule, [
                        ...conditions,
                        { id: `skip_${Date.now()}`, value: "", operator: "and" },
                      ]);
                    }}
                    className="text-xs text-sky-400 hover:text-sky-300"
                  >
                    + {localized.add || "Add"}
                  </button>
                </div>
                <div className="space-y-1">
                  {displayedSkipConditions(rule).map((condition, conditionIndex, conditions) => {
                    const groupIndex = skipGroupIndex(conditions, conditionIndex);
                    const borderClass = skipGroupBorderClasses[groupIndex % skipGroupBorderClasses.length];
                    return (
                      <div key={condition.id} className="flex items-center gap-1">
                        {conditionIndex > 0 && (
                          <select
                            value={condition.operator || "and"}
                            onChange={(event) =>
                              updateSkipConditions(
                                rule,
                                conditions.map((candidate) =>
                                  candidate.id === condition.id
                                    ? {
                                        ...candidate,
                                        operator: event.target.value as "and" | "or",
                                      }
                                    : candidate,
                                ),
                              )
                            }
                            className={`w-14 p-1 text-xs bg-gray-700 text-white border-2 ${borderClass} rounded`}
                            title="AND binds more tightly than OR"
                          >
                            <option value="and">AND</option>
                            <option value="or">OR</option>
                          </select>
                        )}
                        <input
                          type="text"
                          value={condition.value}
                          onChange={(event) =>
                            updateSkipConditions(
                              rule,
                              conditions.map((candidate) =>
                                candidate.id === condition.id ? { ...candidate, value: event.target.value } : candidate,
                              ),
                            )
                          }
                          placeholder={
                            localized.nodeEditorEditTextFileSkipIfContainsPlaceholder ||
                            "skip the file if it already contains..."
                          }
                          className={`flex-1 p-1 text-xs bg-gray-700 text-white border-2 ${borderClass} rounded font-mono`}
                        />
                        <button
                          onClick={() => {
                            const remaining = conditions.filter((candidate) => candidate.id !== condition.id);
                            updateSkipConditions(
                              rule,
                              remaining.length > 0
                                ? remaining.map((candidate, index) =>
                                    index === 0 ? { ...candidate, operator: undefined } : candidate,
                                  )
                                : [{ id: `skip_${rule.id}_0`, value: "" }],
                            );
                          }}
                          className="text-xs text-red-400 hover:text-red-300"
                        >
                          ✕
                        </button>
                      </div>
                    );
                  })}
                </div>
                {displayedSkipConditions(rule).length > 1 && (
                  <div className="mt-1 text-[10px] text-gray-500">
                    {localized.nodeEditorEditTextFileSkipPrecedence ||
                      "Same color = one AND group; OR separates color groups."}
                  </div>
                )}
              </div>

              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={rule.required === true}
                  onChange={(event) => updateRule(rule.id, { required: event.target.checked })}
                  className="w-3 h-3"
                />
                <span className="text-xs text-gray-300">
                  {localized.nodeEditorEditTextFileRequired || "report if it matches nothing at game start"}
                </span>
              </label>
            </div>
          ))
        )}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};

/** Configures a packed ONNX bundle or a single packed ONNX model for TableSelection input. */
// Parses text that must hold a JSON object, returning the object or the message to show.
const parseJsonObject = (text: string): { value: object } | { error: string } => {
  try {
    const value: unknown = JSON.parse(text);
    if (!value || typeof value !== "object" || Array.isArray(value)) return { error: "Enter a JSON object" };
    return { value };
  } catch (error) {
    return { error: error instanceof Error ? error.message : String(error) };
  }
};

export const OnnxFlowNode: React.FC<{ data: OnnxFlowNodeData; id: string }> = ({ data: savedData, id }) => {
  const { isActive: isNodeEditorActive, modalRoot } = useNodeEditorPanel();
  const [draft, setDraft] = useState<OnnxFlowNodeData | null>(null);
  const isEditorOpen = draft !== null;
  const data = draft ?? savedData;
  const rootTableName = (data.rootTableName || "main_units_tables").replace(/^db[\\/]/i, "");
  const rootTableNames = [
    ...new Set([
      rootTableName,
      "main_units_tables",
      ...Object.keys(data.DBNameToDBVersions || {})
        .map((name) => name.replace(/^db[\\/]/i, ""))
        .filter((name) => name.endsWith("_tables")),
    ]),
  ].sort();
  const mods = useAppSelector((state) => state.app.currentPreset.mods).filter((mod) => mod.isEnabled && !!mod.path);
  const flowSourcePack = useFlowSourcePack();
  const flowOptions = useFlowOptions();
  const selectedPackName = data.selectedPackName || "";
  const selectedMod = mods.find((mod) => mod.name === selectedPackName);
  const packPath = selectedPackName ? selectedMod?.path : flowSourcePack.path;
  const [inspection, setInspection] = useState<any>();
  const [inspectionError, setInspectionError] = useState("");
  const [loading, setLoading] = useState(false);
  const [reload, setReload] = useState(0);
  const [inputBindingsText, setInputBindingsText] = useState(() => JSON.stringify(data.inputBindings || {}, null, 2));
  const [outputBindingsText, setOutputBindingsText] = useState(() =>
    JSON.stringify(data.outputBindings || {}, null, 2),
  );
  const [standaloneBindingsText, setStandaloneBindingsText] = useState(() =>
    JSON.stringify(data.standaloneInputBindings || {}, null, 2),
  );
  const [mappingError, setMappingError] = useState("");
  const [strengthText, setStrengthText] = useState(String(data.strength ?? 1));
  const [inputSearch, setInputSearch] = useState("");
  const [inputWarningFilter, setInputWarningFilter] = useState<string>();
  const inputMappingListRef = useRef<HTMLDivElement>(null);
  const [outputSearch, setOutputSearch] = useState("");
  const [selectedInputKey, setSelectedInputKey] = useState("");
  const [selectedOutputKey, setSelectedOutputKey] = useState("");
  const updateNode = (patch: Partial<OnnxFlowNodeData>) =>
    setDraft((current) => (current ? { ...current, ...patch } : current));
  const openConfiguration = () => {
    setMappingError("");
    setInputWarningFilter(undefined);
    setInputSearch("");
    setInputBindingsText(JSON.stringify(savedData.inputBindings || {}, null, 2));
    setOutputBindingsText(JSON.stringify(savedData.outputBindings || {}, null, 2));
    setStandaloneBindingsText(JSON.stringify(savedData.standaloneInputBindings || {}, null, 2));
    setStrengthText(String(savedData.strength ?? 1));
    setDraft({ ...savedData });
  };

  useEffect(() => {
    if (!isEditorOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setDraft(null);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [isEditorOpen]);

  useEffect(() => {
    setInputBindingsText(JSON.stringify(data.inputBindings || {}, null, 2));
  }, [data.inputBindings]);
  useEffect(() => {
    setOutputBindingsText(JSON.stringify(data.outputBindings || {}, null, 2));
  }, [data.outputBindings]);
  useEffect(() => {
    setStandaloneBindingsText(JSON.stringify(data.standaloneInputBindings || {}, null, 2));
  }, [data.standaloneInputBindings]);
  useEffect(() => setStrengthText(String(data.strength ?? 1)), [data.strength]);

  useEffect(() => {
    let cancelled = false;
    setInspection(undefined);
    setInspectionError("");
    if (!isEditorOpen || !isNodeEditorActive) {
      setLoading(false);
      return;
    }
    if (!packPath) {
      setLoading(false);
      setInspectionError(
        selectedPackName ? "The selected pack is unavailable" : "Save this flow to a pack or select a source pack",
      );
      return;
    }
    const inspect = window.api?.inspectOnnxFlowPack;
    if (!inspect) {
      setInspectionError("ONNX pack inspection is unavailable");
      return;
    }
    setLoading(true);
    inspect({
      packPath,
      mode: data.mode || "bundle",
      rootTableName: data.rootTableName || "main_units_tables",
      modelsDirectory: data.modelsDirectory,
      modelsManifestPath: data.modelsManifestPath,
      preprocessorManifestPath: data.preprocessorManifestPath,
      preprocessorModelPath: data.preprocessorModelPath,
      standaloneModelPath: data.standaloneModelPath,
    })
      .then((result) => {
        if (cancelled) return;
        if (!result.success) {
          setInspectionError(result.error || "Unable to inspect ONNX files");
          return;
        }
        setInspection(result);
        setInspectionError("");
      })
      .catch((error) => {
        if (!cancelled) setInspectionError(error instanceof Error ? error.message : String(error));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [
    isEditorOpen,
    isNodeEditorActive,
    packPath,
    selectedPackName,
    data.mode,
    data.rootTableName,
    data.modelsDirectory,
    data.modelsManifestPath,
    data.preprocessorManifestPath,
    data.preprocessorModelPath,
    data.standaloneModelPath,
    reload,
  ]);

  // Re-inspection can now resolve a previously ambiguous input. Keep explicit author mappings.
  useEffect(() => {
    if (!inspection) return;
    setDraft((current) => {
      if (!current) return current;
      let changed = false;
      const inputBindings = { ...current.inputBindings };
      const standaloneInputBindings = { ...current.standaloneInputBindings };
      for (const input of inspection.inputs || []) {
        if (!input.defaultBinding || input.defaultBinding.kind === "unresolved") continue;
        if (inspection.mode === "standalone") {
          const bindings = standaloneInputBindings[input.name];
          if (bindings?.[0]?.kind !== "unresolved") continue;
          standaloneInputBindings[input.name] = [input.defaultBinding, ...bindings.slice(1)];
        } else {
          if (inputBindings[input.name]?.kind !== "unresolved") continue;
          inputBindings[input.name] = input.defaultBinding;
        }
        changed = true;
      }
      return changed ? { ...current, inputBindings, standaloneInputBindings } : current;
    });
  }, [inspection]);

  useEffect(() => {
    if (!inspection) return;
    if (inspection.mode === "standalone") {
      const standaloneInputBindings = { ...(data.standaloneInputBindings || {}) } as Record<string, OnnxInputBinding[]>;
      for (const input of inspection.inputs || []) {
        if (standaloneInputBindings[input.name]) continue;
        standaloneInputBindings[input.name] = Array.from({ length: input.width || 1 }, (_unused, index) =>
          index === 0 && input.defaultBinding
            ? input.defaultBinding
            : ({ kind: "unresolved", reason: `Assign feature ${index + 1}` } as OnnxInputBinding),
        );
      }
      if (JSON.stringify(standaloneInputBindings) !== JSON.stringify(data.standaloneInputBindings || {})) {
        updateNode({ standaloneInputBindings });
      }
    } else {
      const inputBindings = { ...(data.inputBindings || {}) } as Record<string, OnnxInputBinding>;
      for (const input of inspection.inputs || []) {
        if (!inputBindings[input.name] && input.defaultBinding) inputBindings[input.name] = input.defaultBinding;
      }
      if (JSON.stringify(inputBindings) !== JSON.stringify(data.inputBindings || {})) updateNode({ inputBindings });
    }

    const outputBindings = { ...(data.outputBindings || {}) } as Record<string, any>;
    if (inspection.mode === "bundle") {
      for (const model of inspection.models || []) {
        if (outputBindings[model.key]) continue;
        const paths = model.paths || [];
        outputBindings[model.key] = {
          ...(model.defaultBinding || {}),
          enabled: paths.length === 1,
          path: paths.length === 1 ? paths[0] : model.defaultBinding?.path || [],
        };
      }
    } else if (!outputBindings.standalone && inspection.defaultOutput) {
      const paths = inspection.defaultOutput.paths || [];
      outputBindings.standalone = {
        enabled: true,
        tableName: inspection.defaultOutput.tableName,
        column: inspection.defaultOutput.column,
        path: paths.length === 1 ? paths[0] : [],
        mode: "replace",
      };
    }
    if (JSON.stringify(outputBindings) !== JSON.stringify(data.outputBindings || {})) updateNode({ outputBindings });
  }, [inspection, data.inputBindings, data.outputBindings, data.standaloneInputBindings]);

  const applyJson = (text: string, field: "inputBindings" | "outputBindings" | "standaloneInputBindings") => {
    // Parsed outside a try: React Compiler cannot compile a throw inside try/catch.
    const parsed = parseJsonObject(text);
    if ("error" in parsed) {
      setMappingError(parsed.error);
      return;
    }
    const value = parsed.value;
    setMappingError("");
    if (field === "inputBindings") updateNode({ inputBindings: value as Record<string, OnnxInputBinding> });
    else if (field === "outputBindings") updateNode({ outputBindings: value as OnnxFlowNodeData["outputBindings"] });
    else updateNode({ standaloneInputBindings: value as Record<string, OnnxInputBinding[]> });
  };

  const inputSummary = (binding: any) => {
    if (!binding) return "unassigned";
    if (binding.kind === "column") return `${binding.tableName}.${binding.column}`;
    if (binding.kind === "constant") return `constant ${String(binding.value)}`;
    if (binding.kind === "reference-present") return `${binding.tableName} reference present`;
    if (binding.kind === "column-present") return `${binding.tableName}.${binding.column} populated`;
    return binding.reason || "unresolved";
  };
  const columnCandidates = (featureType: "float32" | "string") =>
    (inspection?.bindingCandidates?.columns || []).filter((option: any) =>
      featureType === "float32"
        ? ["Boolean", "I16", "I32", "I64", "F32", "F64", "ColourRGB"].includes(option.fieldType)
        : ["StringU8", "StringU16", "OptionalStringU8", "OptionalStringU16"].includes(option.fieldType),
    );
  const outputCandidates = () =>
    (inspection?.bindingCandidates?.columns || []).filter((option: any) =>
      ["Boolean", "I16", "I32", "I64", "F32", "F64"].includes(option.fieldType),
    );
  const candidateMatches = (binding: any, candidate: any) =>
    binding?.tableName === candidate.tableName &&
    binding?.column === candidate.column &&
    JSON.stringify(binding?.path || []) === JSON.stringify(candidate.path || []);
  const setBundleInputBinding = (name: string, binding: OnnxInputBinding) =>
    updateNode({ inputBindings: { ...(data.inputBindings || {}), [name]: binding } });
  const setStandaloneInputBinding = (name: string, index: number, binding: OnnxInputBinding) => {
    const next = { ...(data.standaloneInputBindings || {}) } as Record<string, OnnxInputBinding[]>;
    const values = [...(next[name] || [])];
    values[index] = binding;
    next[name] = values;
    updateNode({ standaloneInputBindings: next });
  };
  const renderInputBinding = (input: any, index: number, current: OnnxInputBinding) => {
    const columns = columnCandidates(input.type);
    const references = inspection?.bindingCandidates?.references || [];
    const presenceColumns = inspection?.bindingCandidates?.columns || [];
    const matchingPresence =
      current?.kind === "column-present"
        ? presenceColumns.find((candidate: any) => candidateMatches(current, candidate))
        : undefined;
    const isReferenceInput = input.name === "is_ranged" || current?.kind === "reference-present";
    const matchingColumn =
      current?.kind === "column" ? columns.find((candidate: any) => candidateMatches(current, candidate)) : undefined;
    const matchingReference =
      current?.kind === "reference-present"
        ? references.find((candidate: any) => candidateMatches(current, candidate))
        : undefined;
    const selected =
      current?.kind === "constant"
        ? "@constant"
        : current?.kind === "unresolved"
          ? "@unresolved"
          : matchingPresence
            ? `present:${matchingPresence.id}`
            : matchingReference
              ? `reference:${matchingReference.id}`
              : matchingColumn
                ? `column:${matchingColumn.id}`
                : "@unresolved";
    const updateBinding = (binding: OnnxInputBinding) =>
      data.mode === "standalone"
        ? setStandaloneInputBinding(input.name, index, binding)
        : setBundleInputBinding(input.name, binding);
    const bindingOptions = [
      { value: "@unresolved", label: "Unassigned" },
      { value: "@constant", label: "Constant" },
      ...columns.map((option: any) => ({ value: `column:${option.id}`, label: option.label })),
      ...(isReferenceInput
        ? references.map((option: any) => ({
            value: `reference:${option.id}`,
            label: `Reference present: ${option.label}`,
          }))
        : []),
      ...(input.type === "float32"
        ? presenceColumns.map((option: any) => ({
            value: `present:${option.id}`,
            label: `Column populated: ${option.label}`,
          }))
        : []),
    ];
    return (
      <div key={`${input.name}:${index}`} className="bg-gray-800 rounded p-3 nodrag">
        <div className="text-sm font-mono text-gray-300 mb-1">
          {input.name}
          {input.width > 1 ? ` feature ${index + 1}` : ""} ({input.type})
        </div>
        <OnnxBindingSelect
          value={selected}
          options={bindingOptions}
          label={`${input.name} input mapping${input.width > 1 ? ` feature ${index + 1}` : ""}`}
          onChange={(value) => {
            if (value === "@constant") updateBinding({ kind: "constant", value: input.type === "float32" ? 0 : "" });
            else if (value === "@unresolved") updateBinding({ kind: "unresolved", reason: "Assign an input" });
            else if (value.startsWith("present:")) {
              const option = presenceColumns.find((candidate: any) => `present:${candidate.id}` === value);
              if (option)
                updateBinding({
                  kind: "column-present",
                  tableName: option.tableName,
                  column: option.column,
                  path: option.path,
                });
            } else if (value.startsWith("reference:")) {
              const option = references.find((candidate: any) => `reference:${candidate.id}` === value);
              if (option) updateBinding({ kind: "reference-present", tableName: option.tableName, path: option.path });
            } else if (value.startsWith("column:")) {
              const option = columns.find((candidate: any) => `column:${candidate.id}` === value);
              if (option)
                updateBinding({
                  kind: "column",
                  tableName: option.tableName,
                  column: option.column,
                  path: option.path,
                });
            }
          }}
        />
        {current?.kind === "constant" && (
          <input
            type={input.type === "float32" ? "number" : "text"}
            step="any"
            value={String(current.value)}
            onChange={(event) =>
              updateBinding({
                kind: "constant",
                value: input.type === "float32" ? Number(event.target.value) : event.target.value,
              })
            }
            className="mt-1 w-full px-3 py-2 text-sm bg-gray-700 border border-gray-600 rounded"
          />
        )}
        {current?.kind === "column" && input.type === "float32" && (
          <label className="flex items-center gap-2 text-sm text-gray-300 mt-1">
            <input
              type="checkbox"
              checked={current.missingAsNaN === true}
              onChange={(event) => updateBinding({ ...current, missingAsNaN: event.target.checked })}
            />
            Pass missing values as NaN for model imputation
          </label>
        )}
      </div>
    );
  };
  const updateOutputBinding = (key: string, patch: Record<string, unknown>) => {
    const current = data.outputBindings?.[key] || {};
    updateNode({ outputBindings: { ...(data.outputBindings || {}), [key]: { ...current, ...patch } } });
  };
  const renderOutputBinding = (key: string, label: string, defaultBinding: any) => {
    const binding = data.outputBindings?.[key] || defaultBinding || {};
    const candidates = outputCandidates();
    const selectedCandidate = candidates.find((candidate: any) => candidateMatches(binding, candidate));
    const options = flowOptions.filter((option) => option.type === "range");
    return (
      <div key={key} className="bg-gray-800 rounded p-3 space-y-2 nodrag">
        <label className="flex items-center gap-2 text-sm font-mono text-gray-200">
          <input
            type="checkbox"
            checked={binding.enabled !== false}
            onChange={(event) => updateOutputBinding(key, { enabled: event.target.checked })}
          />
          <span>{label}</span>
        </label>
        <label className="flex items-center gap-2 text-sm text-gray-300">
          <input
            type="checkbox"
            checked={binding.roundPrediction === true}
            onChange={(event) => updateOutputBinding(key, { roundPrediction: event.target.checked })}
          />
          Round prediction before applying strength
        </label>
        <OnnxBindingSelect
          value={selectedCandidate?.id || ""}
          label={`${label} output destination`}
          options={[
            { value: "", label: "Choose destination column" },
            ...candidates.map((candidate: any) => ({ value: candidate.id, label: candidate.label })),
          ]}
          onChange={(value) => {
            const candidate = candidates.find((item: any) => item.id === value);
            if (candidate)
              updateOutputBinding(key, {
                tableName: candidate.tableName,
                column: candidate.column,
                path: candidate.path,
              });
          }}
        />
        <div className="flex gap-1">
          <select
            value={binding.mode || "replace"}
            onChange={(event) => updateOutputBinding(key, { mode: event.target.value })}
            className="flex-1 px-3 py-2 text-sm bg-gray-700 border border-gray-600 rounded"
          >
            <option value="delta">Delta</option>
            <option value="add">Add</option>
            <option value="replace">Replace</option>
          </select>
          {binding.mode === "delta" && (
            <input
              type="number"
              step="any"
              value={String(binding.strength ?? data.strength ?? 1)}
              onChange={(event) => updateOutputBinding(key, { strength: Number(event.target.value) })}
              className="w-24 px-3 py-2 text-sm bg-gray-700 border border-gray-600 rounded"
            />
          )}
        </div>
        {binding.mode === "delta" && (
          <select
            value={binding.strengthOptionId || ""}
            onChange={(event) => updateOutputBinding(key, { strengthOptionId: event.target.value })}
            className="w-full px-3 py-2 text-sm bg-gray-700 border border-gray-600 rounded"
          >
            <option value="">Use node strength</option>
            {options.map((option) => (
              <option key={option.id} value={option.id}>
                {option.name}
              </option>
            ))}
          </select>
        )}
      </div>
    );
  };
  const inputFeatures = (inspection?.inputs || []).flatMap((input: any) => {
    const width = data.mode === "standalone" ? Math.max(1, input.width || 1) : 1;
    return Array.from({ length: width }, (_unused, index) => {
      const binding =
        data.mode === "standalone"
          ? data.standaloneInputBindings?.[input.name]?.[index] ||
            (index === 0 ? input.defaultBinding : undefined) || {
              kind: "unresolved",
              reason: `Assign feature ${index + 1}`,
            }
          : data.inputBindings?.[input.name] ||
            input.defaultBinding || { kind: "unresolved", reason: "No schema match" };
      return { input, index, binding: binding as OnnxInputBinding, key: `${input.name}\0${index}` };
    });
  });
  const filteredInputFeatures = inputFeatures.filter((feature: any) =>
    inputWarningFilter
      ? feature.key === inputWarningFilter
      : feature.input.name.toLowerCase().includes(inputSearch.toLowerCase()),
  );
  const selectedInput =
    filteredInputFeatures.find((feature: any) => feature.key === selectedInputKey) || filteredInputFeatures[0];
  const outputEntries =
    data.mode === "standalone"
      ? [{ key: "standalone", label: "Standalone output", defaultBinding: data.outputBindings?.standalone }]
      : (inspection?.models || []).map((model: any) => ({
          key: model.key,
          label: model.key,
          defaultBinding: model.defaultBinding,
        }));
  const filteredOutputEntries = outputEntries.filter((entry: any) =>
    entry.label.toLowerCase().includes(outputSearch.toLowerCase()),
  );
  const selectedOutput =
    filteredOutputEntries.find((entry: any) => entry.key === selectedOutputKey) || filteredOutputEntries[0];
  const isUnassignedInput = (binding: OnnxInputBinding | undefined) => !binding || binding.kind === "unresolved";
  const isUnassignedOutput = (binding: any, rootTableName: string) => {
    if (binding?.enabled === false) return false;
    const normalize = (name: string) => name.replace(/^db[\\/]/i, "").toLowerCase();
    return (
      !binding?.tableName ||
      !binding?.column ||
      !Array.isArray(binding.path) ||
      (binding.path.length === 0 && normalize(binding.tableName) !== normalize(rootTableName))
    );
  };
  const mappingWarning = (inputs: number, outputs: number) =>
    [
      inputs ? `${inputs} input${inputs === 1 ? "" : "s"} unassigned` : "",
      outputs ? `${outputs} output destination${outputs === 1 ? "" : "s"} unassigned` : "",
    ]
      .filter(Boolean)
      .join(" · ");
  const savedInputs =
    savedData.mode === "standalone"
      ? Object.values(savedData.standaloneInputBindings || {}).flat()
      : Object.values(savedData.inputBindings || {});
  const savedWarning = mappingWarning(
    savedInputs.filter(isUnassignedInput).length,
    Object.values(savedData.outputBindings || {}).filter((binding) =>
      isUnassignedOutput(binding, savedData.rootTableName || "main_units_tables"),
    ).length,
  );
  const unassignedInputs = inputFeatures.filter((feature: any) => isUnassignedInput(feature.binding));
  const unassignedOutputs = outputEntries.filter((entry: any) =>
    isUnassignedOutput(
      data.outputBindings?.[entry.key] || entry.defaultBinding,
      data.rootTableName || "main_units_tables",
    ),
  );
  const panelWarning = mappingWarning(unassignedInputs.length, unassignedOutputs.length);
  const mappingRowColors = (unassigned: boolean, selected: boolean) =>
    unassigned
      ? `border-amber-600 bg-amber-950 text-amber-200 ${selected ? "ring-2 ring-inset ring-amber-300" : ""}`
      : selected
        ? "border-indigo-500 bg-indigo-700 text-white"
        : "border-transparent bg-gray-800 text-gray-300";

  return (
    <>
      <div className="bg-gray-700 border-2 border-indigo-500 rounded-lg p-3 w-[280px] text-white">
        <Handle type="target" position={Position.Left} className="w-3 h-3 bg-indigo-400" data-input-type="PackFiles" />
        <div className="flex items-center justify-between gap-2">
          <div className="font-medium text-sm">{savedData.label || "ONNX Prediction"}</div>
          <button
            type="button"
            aria-haspopup="dialog"
            onClick={openConfiguration}
            className="nodrag rounded bg-blue-600 px-2 py-1 text-xs hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-400"
          >
            Configure
          </button>
        </div>
        <div className="mt-3 space-y-1 text-xs text-gray-300">
          <div className="truncate" title={savedData.selectedPackName || flowSourcePack.name || "Owning flow pack"}>
            {savedData.selectedPackName || flowSourcePack.name || "Owning flow pack"}
          </div>
          <div>{savedData.mode === "standalone" ? "Standalone model" : "Model bundle"}</div>
          <div className="truncate" title={savedData.rootTableName || "main_units_tables"}>
            {savedData.rootTableName || "main_units_tables"}
          </div>
          <div>
            {savedInputs.length} inputs ·{" "}
            {Object.values(savedData.outputBindings || {}).filter((binding) => binding.enabled !== false).length}{" "}
            enabled outputs
          </div>
        </div>
        {savedWarning && (
          <div role="status" aria-live="polite" className="mt-2 text-xs text-amber-200">
            ⚠ {savedWarning}
          </div>
        )}
        <div className="mt-2 text-xs text-gray-400">Output: TableSelection</div>
        <Handle
          type="source"
          position={Position.Right}
          className="w-3 h-3 bg-indigo-400"
          data-output-type="TableSelection"
        />
      </div>
      {isEditorOpen && (
        <Modal
          root={modalRoot ?? undefined}
          show={isNodeEditorActive}
          size="5xl"
          position="center"
          aria-labelledby={`onnx-config-title-${id}`}
          aria-modal="true"
          onClose={() => setDraft(null)}
          explicitClasses={[
            "max-w-5xl!",
            "h-[90vh]!",
            "max-h-[90vh]!",
            "overflow-hidden",
            "first-child-div-second-child-div-flex-grow",
            "first-child-div-flex-col",
          ]}
        >
          <Modal.Header>
            <span id={`onnx-config-title-${id}`}>Configure ONNX Prediction</span>
          </Modal.Header>
          <Modal.Body onWheel={stopWheelPropagation}>
            <div className="space-y-4 text-sm leading-6 nodrag nowheel">
              <label className="block text-sm text-gray-300">Source pack</label>
              <select
                value={selectedPackName}
                onChange={(event) => updateNode({ selectedPackName: event.target.value })}
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded"
              >
                <option value="">Owning flow pack{flowSourcePack.name ? ` (${flowSourcePack.name})` : ""}</option>
                {mods.map((mod) => (
                  <option key={`${mod.name}:${mod.path}`} value={mod.name}>
                    {mod.humanName || mod.name}
                  </option>
                ))}
              </select>
              <label className="block text-sm text-gray-300">Model format</label>
              <select
                value={data.mode || "bundle"}
                onChange={(event) => updateNode({ mode: event.target.value as OnnxFlowNodeData["mode"] })}
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded"
              >
                <option value="bundle">Manifest bundle</option>
                <option value="standalone">Standalone model</option>
              </select>
              <label htmlFor={`onnx-root-table-${id}`} className="block text-sm text-gray-300">
                Root table
              </label>
              <select
                id={`onnx-root-table-${id}`}
                value={rootTableName}
                onChange={(event) => {
                  setInspection(undefined);
                  setInputWarningFilter(undefined);
                  setInputSearch("");
                  updateNode({
                    rootTableName: event.target.value,
                    connectedTableName: event.target.value,
                    inputBindings: {},
                    outputBindings: {},
                    standaloneInputBindings: {},
                  });
                }}
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
              >
                {rootTableNames.map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </select>

              {data.mode === "standalone" ? (
                <>
                  <label className="block text-sm text-gray-300">Packed model path</label>
                  <input
                    value={data.standaloneModelPath || ""}
                    onChange={(event) => updateNode({ standaloneModelPath: event.target.value })}
                    placeholder="models/predictor.onnx"
                    className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
                  />
                  {inspection?.outputs?.length > 0 && (
                    <label className="block text-sm text-gray-300">
                      Output tensor
                      <select
                        value={data.standaloneOutputName || inspection.outputs[0].name}
                        onChange={(event) => updateNode({ standaloneOutputName: event.target.value })}
                        className="mt-1 w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded"
                      >
                        {inspection.outputs.map((output: any) => (
                          <option key={output.name} value={output.name}>
                            {output.name} ({output.type}, {output.shape.join(" × ")})
                          </option>
                        ))}
                      </select>
                    </label>
                  )}
                </>
              ) : (
                <>
                  <label className="block text-sm text-gray-300">Model folder</label>
                  <input
                    value={data.modelsDirectory || "onnx_models"}
                    onChange={(event) => updateNode({ modelsDirectory: event.target.value })}
                    className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
                  />
                  <label className="block text-sm text-gray-300">Models manifest</label>
                  <input
                    value={data.modelsManifestPath || "onnx_models/models.json"}
                    onChange={(event) => updateNode({ modelsManifestPath: event.target.value })}
                    className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
                  />
                  <label className="block text-sm text-gray-300">Preprocessor manifest</label>
                  <input
                    value={data.preprocessorManifestPath || "onnx_models/preprocessor.json"}
                    onChange={(event) => updateNode({ preprocessorManifestPath: event.target.value })}
                    className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
                  />
                  <label className="block text-sm text-gray-300">Preprocessor model</label>
                  <input
                    value={data.preprocessorModelPath || "onnx_models/preprocessor.onnx"}
                    onChange={(event) => updateNode({ preprocessorModelPath: event.target.value })}
                    className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono"
                  />
                </>
              )}

              <div className="flex items-center justify-between">
                <span className="text-sm text-gray-300">
                  {loading
                    ? "Inspecting packed model…"
                    : inspectionError || (inspection ? "Model metadata loaded" : "")}
                </span>
                <button
                  onClick={() => setReload((current) => current + 1)}
                  className="px-2 py-1 bg-indigo-600 hover:bg-indigo-700 rounded text-sm"
                >
                  Inspect
                </button>
              </div>
              {inspection?.errors?.length > 0 && (
                <div className="text-sm text-red-300 whitespace-pre-wrap">{inspection.errors.join("\n")}</div>
              )}
              {inspection?.warnings?.length > 0 && (
                <div className="text-sm text-yellow-200">{inspection.warnings.join("; ")}</div>
              )}
              {inspection && panelWarning && (
                <div
                  role="status"
                  aria-live="polite"
                  className="rounded border border-amber-600 bg-gray-800 p-2 text-sm text-amber-200"
                >
                  <div>⚠ {panelWarning}. Choose these mappings before running.</div>
                  {unassignedInputs.length > 0 && (
                    <div className="mt-3">
                      <div className="font-medium">Unassigned inputs</div>
                      <ul
                        aria-label="Unassigned inputs"
                        className="mt-1 max-h-64 space-y-2 overflow-y-auto scrollable-node-content"
                      >
                        {unassignedInputs.map((feature: any) => (
                          <li key={feature.key} className="wrap-break-word">
                            <button
                              type="button"
                              className="text-left font-mono underline underline-offset-2 hover:text-amber-100 focus:outline-hidden focus:ring-2 focus:ring-amber-300"
                              onClick={() => {
                                setInputSearch(feature.input.name);
                                setInputWarningFilter(feature.key);
                                setSelectedInputKey(feature.key);
                                requestAnimationFrame(() =>
                                  inputMappingListRef.current?.scrollIntoView?.({
                                    block: "nearest",
                                    behavior: "smooth",
                                  }),
                                );
                              }}
                            >
                              {feature.input.name}
                              {feature.input.width > 1 ? ` [${feature.index + 1}]` : ""}
                            </button>
                            <div className="text-gray-300">
                              {(feature.binding.kind === "unresolved" && feature.binding.reason) ||
                                "Choose an input mapping."}
                            </div>
                          </li>
                        ))}
                      </ul>
                    </div>
                  )}
                  {unassignedOutputs.length > 0 && (
                    <div className="mt-3">
                      <div className="font-medium">Unassigned output destinations</div>
                      <ul
                        aria-label="Unassigned output destinations"
                        className="mt-1 max-h-64 space-y-2 overflow-y-auto scrollable-node-content"
                      >
                        {unassignedOutputs.map((entry: any) => {
                          const binding = data.outputBindings?.[entry.key] || entry.defaultBinding;
                          return (
                            <li key={entry.key} className="wrap-break-word">
                              <code>{entry.label}</code>
                              <div className="text-gray-300">
                                {!binding?.tableName || !binding?.column
                                  ? "Choose a destination column."
                                  : `Choose a reference path to ${binding.tableName}.`}
                              </div>
                            </li>
                          );
                        })}
                      </ul>
                    </div>
                  )}
                </div>
              )}

              <label className="block text-sm text-gray-300">
                {data.mode === "standalone" ? "Model inputs" : "Bundle feature bindings"}
              </label>
              <input
                value={inputSearch}
                onChange={(event) => {
                  setInputWarningFilter(undefined);
                  setInputSearch(event.target.value);
                }}
                placeholder="Filter inputs…"
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded nodrag"
              />
              <div
                ref={inputMappingListRef}
                className="max-h-48 overflow-y-auto scrollable-node-content nodrag space-y-1"
              >
                {filteredInputFeatures.map((feature: any) => (
                  <button
                    key={feature.key}
                    onClick={() => setSelectedInputKey(feature.key)}
                    className={`w-full text-left px-3 py-2 rounded border text-sm font-mono ${mappingRowColors(isUnassignedInput(feature.binding), selectedInput?.key === feature.key)}`}
                  >
                    {isUnassignedInput(feature.binding) ? "⚠ Unassigned · " : ""}
                    {feature.input.name}
                    {feature.input.width > 1 ? `[${feature.index + 1}]` : ""} → {inputSummary(feature.binding)}
                  </button>
                ))}
              </div>
              {selectedInput && renderInputBinding(selectedInput.input, selectedInput.index, selectedInput.binding)}

              <label className="block text-sm text-gray-300">Prediction destinations</label>
              <input
                value={outputSearch}
                onChange={(event) => setOutputSearch(event.target.value)}
                placeholder="Filter outputs…"
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded nodrag"
              />
              <div className="space-y-1 max-h-64 overflow-y-auto scrollable-node-content nodrag">
                {filteredOutputEntries.map((entry: any) => {
                  const binding = data.outputBindings?.[entry.key] || entry.defaultBinding || {};
                  const destination = binding.column
                    ? `${binding.tableName}.${binding.column}`
                    : "destination required";
                  return (
                    <button
                      key={entry.key}
                      onClick={() => setSelectedOutputKey(entry.key)}
                      className={`w-full text-left px-3 py-2 rounded border text-sm font-mono ${mappingRowColors(isUnassignedOutput(binding, data.rootTableName || "main_units_tables"), selectedOutput?.key === entry.key)}`}
                    >
                      {isUnassignedOutput(binding, data.rootTableName || "main_units_tables")
                        ? "⚠ Unassigned · "
                        : binding.enabled === false
                          ? "□ "
                          : "☑ "}
                      {entry.label} → {destination}
                    </button>
                  );
                })}
              </div>
              {selectedOutput &&
                renderOutputBinding(selectedOutput.key, selectedOutput.label, selectedOutput.defaultBinding)}
              <details className="text-sm text-gray-300 nodrag">
                <summary className="cursor-pointer">Advanced JSON mappings</summary>
                <div className="mt-2 space-y-2">
                  <textarea
                    value={data.mode === "standalone" ? standaloneBindingsText : inputBindingsText}
                    onChange={(event) =>
                      data.mode === "standalone"
                        ? setStandaloneBindingsText(event.target.value)
                        : setInputBindingsText(event.target.value)
                    }
                    onBlur={() =>
                      applyJson(
                        data.mode === "standalone" ? standaloneBindingsText : inputBindingsText,
                        data.mode === "standalone" ? "standaloneInputBindings" : "inputBindings",
                      )
                    }
                    rows={5}
                    spellCheck={false}
                    className="w-full p-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono nodrag"
                  />
                  <textarea
                    value={outputBindingsText}
                    onChange={(event) => setOutputBindingsText(event.target.value)}
                    onBlur={() => applyJson(outputBindingsText, "outputBindings")}
                    rows={5}
                    spellCheck={false}
                    className="w-full p-2 text-sm bg-gray-800 border border-gray-600 rounded font-mono nodrag"
                  />
                  <div className="text-sm text-gray-400">
                    Column bindings include parent-to-child schema paths. Constants and reference-present checks are
                    available from the input controls.
                  </div>
                </div>
              </details>
              {mappingError && <div className="text-sm text-red-300">{mappingError}</div>}

              <label className="flex items-center gap-2 text-sm text-gray-200">
                <input
                  type="checkbox"
                  checked={data.reuseExistingKeys !== false}
                  onChange={(event) => updateNode({ reuseExistingKeys: event.target.checked })}
                />
                Reuse existing keys for unshared rows
              </label>
              <p className="text-sm text-gray-300">
                Keep a linked row's key when only one selected root row uses it. Shared rows still receive new keys.
                Turn this off to always create new linked keys.
              </p>
              <label className="block text-sm text-gray-300">Default add/delta strength</label>
              <input
                type="number"
                step="any"
                value={strengthText}
                onChange={(event) => setStrengthText(event.target.value)}
                onBlur={() => {
                  const value = Number(strengthText);
                  if (Number.isFinite(value)) updateNode({ strength: value });
                }}
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded"
              />
              <select
                value={data.strengthOptionId || ""}
                onChange={(event) => updateNode({ strengthOptionId: event.target.value })}
                className="w-full px-3 py-2 text-sm bg-gray-800 border border-gray-600 rounded"
              >
                <option value="">Use configured strength</option>
                {flowOptions
                  .filter((option) => option.type === "range")
                  .map((option) => (
                    <option key={option.id} value={option.id}>
                      {option.name}
                    </option>
                  ))}
              </select>
            </div>
          </Modal.Body>
          <Modal.Footer>
            <button
              type="button"
              onClick={() => setDraft(null)}
              className="rounded-lg bg-gray-600 px-4 py-2 text-sm text-white hover:bg-gray-500"
            >
              Cancel
            </button>
            <button
              type="button"
              disabled={!!mappingError}
              onClick={() => {
                const { onUpdateNodeData: _callback, ...patch } = data;
                dispatchNodeDataUpdate(savedData, { ...patch, type: "onnx" });
                setDraft(null);
              }}
              className="rounded-lg bg-blue-600 px-4 py-2 text-sm font-medium text-white hover:bg-blue-700 disabled:opacity-50"
            >
              Apply
            </button>
          </Modal.Footer>
        </Modal>
      )}
    </>
  );
};

type EditXmlFileDraft = Pick<
  EditXmlFileNodeData,
  "targetMode" | "filePath" | "ignoreHierarchy" | "locatorSteps" | "action" | "attributeEdits" | "replacementXml"
>;

type EditXmlFileValidationCode =
  | "pathRequired"
  | "inputUnavailable"
  | "locatorRequired"
  | "elementNameRequired"
  | "elementNameInvalid"
  | "locatorAttributeIncomplete"
  | "locatorAttributeInvalidName"
  | "locatorAttributeDuplicateName"
  | "setAttributeRequired"
  | "setAttributeInvalidName"
  | "setAttributeDuplicateName"
  | "editAttributeRequired"
  | "editAttributeInvalidName"
  | "editAttributeDuplicateName"
  | "editAttributeInvalidRegex"
  | "replacementRequired"
  | "replacementInvalid";

interface EditXmlFileValidationError {
  code: EditXmlFileValidationCode;
  stepIndex?: number;
  attributeIndex?: number;
  editIndex?: number;
}

const createEditXmlId = (prefix: string) => `${prefix}_${Date.now()}_${Math.random().toString(36).slice(2, 7)}`;

const defaultXmlLocatorStep = (id = "locator_1"): XmlLocatorStep => ({
  id,
  elementName: "*",
  attributes: [],
});

const defaultXmlAttributeEdit = (id = "attribute_1"): XmlAttributeEdit => ({
  id,
  name: "",
  newValue: "",
  match: "",
  operation: "replace",
});

const normalizeXmlLocatorAttribute = (value: unknown, index: number): XmlLocatorAttribute => {
  const candidate = value && typeof value === "object" ? (value as Partial<XmlLocatorAttribute>) : {};
  return {
    id: typeof candidate.id === "string" && candidate.id ? candidate.id : `attribute_${index + 1}`,
    name: typeof candidate.name === "string" ? candidate.name : "",
    value: typeof candidate.value === "string" ? candidate.value : "",
  };
};

const normalizeXmlLocatorStep = (value: unknown, index: number): XmlLocatorStep => {
  const candidate = value && typeof value === "object" ? (value as Partial<XmlLocatorStep>) : {};
  const attributes = Array.isArray(candidate.attributes) ? candidate.attributes.map(normalizeXmlLocatorAttribute) : [];
  return {
    id: typeof candidate.id === "string" && candidate.id ? candidate.id : `locator_${index + 1}`,
    elementName: typeof candidate.elementName === "string" ? candidate.elementName : "*",
    attributes,
  };
};

const normalizeXmlAttributeEdit = (value: unknown, index: number): XmlAttributeEdit => {
  const candidate = value && typeof value === "object" ? (value as Partial<XmlAttributeEdit>) : {};
  return {
    id: typeof candidate.id === "string" && candidate.id ? candidate.id : `attribute_${index + 1}`,
    name: typeof candidate.name === "string" ? candidate.name : "",
    newValue: typeof candidate.newValue === "string" ? candidate.newValue : "",
    match: typeof candidate.match === "string" ? candidate.match : "",
    operation:
      candidate.operation === "regexReplace" || candidate.operation === "formula" || candidate.operation === "replace"
        ? candidate.operation
        : "replace",
  };
};

const normalizeEditXmlFileDraft = (data: Partial<EditXmlFileNodeData>): EditXmlFileDraft => {
  const locatorSteps = Array.isArray(data.locatorSteps)
    ? data.locatorSteps.map(normalizeXmlLocatorStep)
    : [defaultXmlLocatorStep()];
  const attributeEdits = Array.isArray(data.attributeEdits)
    ? data.attributeEdits.map(normalizeXmlAttributeEdit)
    : [defaultXmlAttributeEdit()];

  return {
    targetMode: data.targetMode === "input" ? "input" : "path",
    filePath: typeof data.filePath === "string" ? data.filePath : "",
    ignoreHierarchy: data.ignoreHierarchy !== false,
    locatorSteps: locatorSteps.length > 0 ? locatorSteps : [defaultXmlLocatorStep()],
    action:
      data.action === "replaceElement"
        ? "replaceElement"
        : data.action === "editAttributes"
          ? "editAttributes"
          : "setAttributes",
    attributeEdits,
    replacementXml: typeof data.replacementXml === "string" ? data.replacementXml : "",
  };
};

export const getEditXmlFileValidationErrors = (
  draft: EditXmlFileDraft,
  inputType: EditXmlFileNodeData["inputType"],
): EditXmlFileValidationError[] => {
  const errors: EditXmlFileValidationError[] = [];

  if (draft.targetMode === "path" && !draft.filePath.trim()) {
    errors.push({ code: "pathRequired" });
  }
  if (draft.targetMode === "input" && inputType !== "TableSelection") {
    errors.push({ code: "inputUnavailable" });
  }
  if (draft.locatorSteps.length === 0) {
    errors.push({ code: "locatorRequired" });
  }

  draft.locatorSteps.forEach((step, stepIndex) => {
    if (!step.elementName.trim()) {
      errors.push({ code: "elementNameRequired", stepIndex });
    } else if (step.elementName.trim() !== "*" && !isValidXmlNameTemplate(step.elementName.trim())) {
      errors.push({ code: "elementNameInvalid", stepIndex });
    }
    const locatorAttributeNames = new Set<string>();
    step.attributes.forEach((attribute, attributeIndex) => {
      if (!attribute.name.trim() || !attribute.value.trim()) {
        errors.push({ code: "locatorAttributeIncomplete", stepIndex, attributeIndex });
        return;
      }
      if (!isValidXmlNameTemplate(attribute.name.trim())) {
        errors.push({ code: "locatorAttributeInvalidName", stepIndex, attributeIndex });
      } else if (locatorAttributeNames.has(attribute.name.trim())) {
        errors.push({ code: "locatorAttributeDuplicateName", stepIndex, attributeIndex });
      } else {
        locatorAttributeNames.add(attribute.name.trim());
      }
    });
  });

  if (draft.action === "setAttributes") {
    const hasCompleteEdit = draft.attributeEdits.some((edit) => edit.name.trim() && edit.newValue.trim());
    if (!hasCompleteEdit) {
      errors.push({ code: "setAttributeRequired" });
    }
    const mutationNames = new Set<string>();
    draft.attributeEdits.forEach((edit, editIndex) => {
      if ((edit.name.trim() || edit.newValue.trim()) && (!edit.name.trim() || !edit.newValue.trim())) {
        errors.push({ code: "setAttributeRequired", editIndex });
        return;
      }
      if (!edit.name.trim() || !edit.newValue.trim()) return;
      if (!isValidXmlNameTemplate(edit.name.trim())) {
        errors.push({ code: "setAttributeInvalidName", editIndex });
      } else if (mutationNames.has(edit.name.trim())) {
        errors.push({ code: "setAttributeDuplicateName", editIndex });
      } else {
        mutationNames.add(edit.name.trim());
      }
    });
  }
  if (draft.action === "editAttributes") {
    const hasCompleteEdit = draft.attributeEdits.some((edit) => {
      const operation = edit.operation || "replace";
      const operationInput = operation === "formula" ? edit.newValue : edit.match || "";
      return edit.name.trim() && operationInput.trim();
    });
    if (!hasCompleteEdit) {
      errors.push({ code: "editAttributeRequired" });
    }
    const mutationNames = new Set<string>();
    draft.attributeEdits.forEach((edit, editIndex) => {
      const operation = edit.operation || "replace";
      const match = edit.match || "";
      const operationInput = operation === "formula" ? edit.newValue : match;
      const hasAnyInput = Boolean(edit.name.trim() || match || edit.newValue);
      if (!hasAnyInput) return;
      if (!edit.name.trim() || !operationInput.trim()) {
        errors.push({ code: "editAttributeRequired", editIndex });
        return;
      }
      if (!isValidXmlNameTemplate(edit.name.trim())) {
        errors.push({ code: "editAttributeInvalidName", editIndex });
      } else if (mutationNames.has(edit.name.trim())) {
        errors.push({ code: "editAttributeDuplicateName", editIndex });
      } else {
        mutationNames.add(edit.name.trim());
      }
      if (operation === "regexReplace") {
        try {
          new RegExp(match, "g");
        } catch {
          errors.push({ code: "editAttributeInvalidRegex", editIndex });
        }
      }
    });
  }
  if (draft.action === "replaceElement") {
    if (!draft.replacementXml.trim()) {
      errors.push({ code: "replacementRequired" });
    } else if (!isSingleXmlElementTemplate(draft.replacementXml)) {
      errors.push({ code: "replacementInvalid" });
    }
  }

  return errors;
};

const getEditXmlValidationMessage = (
  error: EditXmlFileValidationError,
  localized: ReturnType<typeof useLocalizations>,
) => {
  switch (error.code) {
    case "pathRequired":
      return localized.nodeEditorEditXmlFilePathRequired || "Enter an exact XML file path.";
    case "inputUnavailable":
      return localized.nodeEditorEditXmlFileInputUnavailable || "Previous output requires a TableSelection input.";
    case "locatorRequired":
      return localized.nodeEditorEditXmlFileLocatorRequired || "Add at least one locator step.";
    case "elementNameRequired":
      return `${localized.nodeEditorEditXmlFileElementNameRequired || "Enter an element name for locator step"} ${
        (error.stepIndex ?? 0) + 1
      }.`;
    case "elementNameInvalid":
      return `${localized.nodeEditorEditXmlFileElementNameInvalid || "Enter a valid XML element name for locator step"} ${
        (error.stepIndex ?? 0) + 1
      }.`;
    case "locatorAttributeIncomplete":
      return `${localized.nodeEditorEditXmlFileLocatorAttributeIncomplete || "Complete the name and value for locator step"} ${
        (error.stepIndex ?? 0) + 1
      }.`;
    case "locatorAttributeInvalidName":
      return localized.nodeEditorEditXmlFileAttributeNameInvalid || "Enter a valid XML attribute name.";
    case "locatorAttributeDuplicateName":
      return (
        localized.nodeEditorEditXmlFileLocatorAttributeDuplicate ||
        "Use each locator attribute name only once per step."
      );
    case "setAttributeRequired":
      return localized.nodeEditorEditXmlFileSetAttributeRequired || "Add at least one complete attribute edit.";
    case "setAttributeInvalidName":
      return localized.nodeEditorEditXmlFileAttributeNameInvalid || "Enter a valid XML attribute name.";
    case "setAttributeDuplicateName":
      return localized.nodeEditorEditXmlFileAttributeDuplicate || "Use each attribute name only once per edit.";
    case "editAttributeRequired":
      return (
        localized.nodeEditorEditXmlFileEditAttributeRequired ||
        "Complete each edit with an attribute and match or formula."
      );
    case "editAttributeInvalidName":
      return localized.nodeEditorEditXmlFileAttributeNameInvalid || "Enter a valid XML attribute name.";
    case "editAttributeDuplicateName":
      return localized.nodeEditorEditXmlFileAttributeDuplicate || "Use each attribute name only once per edit.";
    case "editAttributeInvalidRegex":
      return localized.nodeEditorEditXmlFileInvalidRegex || "Enter a valid regular expression.";
    case "replacementRequired":
      return localized.nodeEditorEditXmlFileReplacementRequired || "Enter replacement XML.";
    case "replacementInvalid":
      return localized.nodeEditorEditXmlFileReplacementInvalid || "Enter one well-formed XML element.";
  }
};

const formatXmlLocatorStep = (step: XmlLocatorStep) => {
  const attributes = step.attributes
    .filter((attribute) => attribute.name || attribute.value)
    .map((attribute) => `${attribute.name}="${attribute.value}"`)
    .join(" AND ");
  return `${step.elementName || "*"}${attributes ? ` [${attributes}]` : ""}`;
};

export const EditXmlFileNode: React.FC<{ data: EditXmlFileNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const { isActive: isNodeEditorActive, modalRoot } = useNodeEditorPanel();
  const inputType = data.inputType || "PackFiles";
  const [isEditorOpen, setIsEditorOpen] = useState(false);
  const [isDiscardConfirmationOpen, setIsDiscardConfirmationOpen] = useState(false);
  const [isDirty, setIsDirty] = useState(false);
  const [draft, setDraft] = useState<EditXmlFileDraft>(() => normalizeEditXmlFileDraft(data));

  // Keep the compact card in sync with external graph patches while preserving the local modal draft.
  const displayedDraft = isEditorOpen ? draft : normalizeEditXmlFileDraft(data);
  const validationErrors = getEditXmlFileValidationErrors(displayedDraft, inputType);
  const isValid = validationErrors.length === 0;
  const firstValidationMessage = validationErrors[0]
    ? getEditXmlValidationMessage(validationErrors[0], localized)
    : localized.nodeEditorEditXmlFileValidationValid || "Ready to edit one matching XML element.";

  const requestClose = React.useCallback(() => {
    if (isDirty) {
      setIsDiscardConfirmationOpen(true);
      return;
    }

    setIsEditorOpen(false);
  }, [isDirty]);

  React.useEffect(() => {
    if (!isEditorOpen) return;

    const handleEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      requestClose();
    };
    document.addEventListener("keydown", handleEscape);
    return () => document.removeEventListener("keydown", handleEscape);
  }, [isEditorOpen, requestClose]);

  const openEditor = () => {
    setDraft(normalizeEditXmlFileDraft(data));
    setIsDirty(false);
    setIsDiscardConfirmationOpen(false);
    setIsEditorOpen(true);
  };

  const closeEditorWithoutSaving = () => {
    setIsEditorOpen(false);
    setIsDirty(false);
    setIsDiscardConfirmationOpen(false);
  };

  const updateDraft = (updater: (current: EditXmlFileDraft) => EditXmlFileDraft) => {
    setDraft((current) => updater(current));
    setIsDirty(true);
  };

  const updateLocatorStep = (stepId: string, updates: Partial<XmlLocatorStep>) =>
    updateDraft((current) => ({
      ...current,
      locatorSteps: current.locatorSteps.map((step) => (step.id === stepId ? { ...step, ...updates } : step)),
    }));

  const updateLocatorAttribute = (stepId: string, attributeId: string, updates: Partial<XmlLocatorAttribute>) =>
    updateDraft((current) => ({
      ...current,
      locatorSteps: current.locatorSteps.map((step) =>
        step.id === stepId
          ? {
              ...step,
              attributes: step.attributes.map((attribute) =>
                attribute.id === attributeId ? { ...attribute, ...updates } : attribute,
              ),
            }
          : step,
      ),
    }));

  const addLocatorStep = () =>
    updateDraft((current) => ({
      ...current,
      locatorSteps: [...current.locatorSteps, defaultXmlLocatorStep(createEditXmlId("locator"))],
    }));

  const removeLocatorStep = (stepId: string) =>
    updateDraft((current) =>
      current.locatorSteps.length <= 1
        ? current
        : {
            ...current,
            locatorSteps: current.locatorSteps.filter((step) => step.id !== stepId),
          },
    );

  const addLocatorAttribute = (stepId: string) =>
    updateDraft((current) => ({
      ...current,
      locatorSteps: current.locatorSteps.map((step) =>
        step.id === stepId
          ? {
              ...step,
              attributes: [...step.attributes, { id: createEditXmlId("locator-attribute"), name: "", value: "" }],
            }
          : step,
      ),
    }));

  const removeLocatorAttribute = (stepId: string, attributeId: string) =>
    updateDraft((current) => ({
      ...current,
      locatorSteps: current.locatorSteps.map((step) =>
        step.id === stepId
          ? { ...step, attributes: step.attributes.filter((attribute) => attribute.id !== attributeId) }
          : step,
      ),
    }));

  const updateAttributeEdit = (editId: string, updates: Partial<XmlAttributeEdit>) =>
    updateDraft((current) => ({
      ...current,
      attributeEdits: current.attributeEdits.map((edit) => (edit.id === editId ? { ...edit, ...updates } : edit)),
    }));

  const addAttributeEdit = () =>
    updateDraft((current) => ({
      ...current,
      attributeEdits: [...current.attributeEdits, defaultXmlAttributeEdit(createEditXmlId("edit-attribute"))],
    }));

  const removeAttributeEdit = (editId: string) =>
    updateDraft((current) => ({
      ...current,
      attributeEdits: current.attributeEdits.filter((edit) => edit.id !== editId),
    }));

  const handleDone = () => {
    const errors = getEditXmlFileValidationErrors(draft, inputType);
    if (errors.length > 0) return;

    dispatchNodeDataUpdate(data, {
      nodeId: id,
      targetMode: draft.targetMode,
      filePath: draft.filePath,
      ignoreHierarchy: draft.ignoreHierarchy,
      locatorSteps: draft.locatorSteps as unknown as Record<string, unknown>[],
      action: draft.action,
      attributeEdits: draft.attributeEdits as unknown as Record<string, unknown>[],
      replacementXml: draft.replacementXml,
    });
    closeEditorWithoutSaving();
  };

  const targetSummary =
    displayedDraft.targetMode === "input"
      ? localized.nodeEditorEditXmlFilePreviousOutput || "Previous output"
      : displayedDraft.filePath.trim() || localized.nodeEditorEditXmlFilePathRequired || "Exact path required";
  const firstLocatorLabel = displayedDraft.ignoreHierarchy
    ? localized.nodeEditorEditXmlFileFindInComponents || "Find in <components>"
    : localized.nodeEditorEditXmlFileFindInDocument || "Find in document";
  const locatorSummary = [firstLocatorLabel, ...displayedDraft.locatorSteps.map(formatXmlLocatorStep)].join(" › ");
  const actionSummary =
    displayedDraft.action === "setAttributes"
      ? `${localized.nodeEditorEditXmlFileSetAttributes || "Set attributes"}: ${
          displayedDraft.attributeEdits
            .filter((edit) => edit.name || edit.newValue)
            .map((edit) => `${edit.name} → ${edit.newValue}`)
            .join(", ") ||
          localized.nodeEditorEditXmlFileNoAttributeEdits ||
          "no attribute edits"
        }`
      : displayedDraft.action === "editAttributes"
        ? `${localized.nodeEditorEditXmlFileEditAttributes || "Edit attributes"}: ${
            displayedDraft.attributeEdits
              .filter((edit) => edit.name || edit.match || edit.newValue)
              .map((edit) => `${edit.name} (${edit.operation || "replace"})`)
              .join(", ") ||
            localized.nodeEditorEditXmlFileNoAttributeEdits ||
            "no attribute edits"
          }`
        : localized.nodeEditorEditXmlFileReplaceElement || "Replace element";

  return (
    <>
      <div className="relative min-w-[300px] max-w-[360px] rounded-lg border-2 border-sky-500 bg-gray-700 p-3 text-white">
        <Handle
          type="target"
          position={Position.Left}
          className="w-3 h-3 bg-blue-500"
          data-input-type="PackFiles,TableSelection"
        />

        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0">
            <div className="text-sm font-bold text-white">
              {localized.nodeEditorEditXmlFileTitle || "Edit XML File"}
              <DeepCloneHelp
                text={
                  localized.nodeEditorEditXmlFileHelp ||
                  "An exact path resolves to the highest-priority pack copy. Previous output must contain one file. The locator must select exactly one XML element to edit. Text fields accept flow option placeholders such as {{optionId}}, including element and attribute names and values in the locator and action, and replacement XML."
                }
              />
            </div>
            <p className="mt-1 text-xs text-gray-300">
              {localized.nodeEditorNodeEditXmlFileDescription ||
                "Edits one exact XML element selected by a structural locator"}
            </p>
          </div>
          <button
            type="button"
            onClick={openEditor}
            aria-haspopup="dialog"
            className="shrink-0 rounded bg-sky-600 px-2 py-1 text-xs text-white hover:bg-sky-700 focus:outline-hidden focus:ring-2 focus:ring-sky-400"
          >
            {localized.nodeEditorEditXmlFileEdit || "Edit"}
          </button>
        </div>

        <div className="mt-3 space-y-1 text-xs">
          <div className="flex gap-1">
            <span className="shrink-0 text-gray-400">{localized.nodeEditorEditXmlFileTargetLabel || "Target:"}</span>
            <span className="min-w-0 truncate" title={targetSummary}>
              {targetSummary}
            </span>
          </div>
          <div className="flex gap-1">
            <span className="shrink-0 text-gray-400">{localized.nodeEditorEditXmlFileLocatorLabel || "Locator:"}</span>
            <span className="min-w-0 truncate" title={locatorSummary}>
              {locatorSummary}
            </span>
          </div>
          <div className="flex gap-1">
            <span className="shrink-0 text-gray-400">{localized.nodeEditorEditXmlFileActionLabel || "Action:"}</span>
            <span className="min-w-0 truncate" title={actionSummary}>
              {actionSummary}
            </span>
          </div>
        </div>

        <div className={`mt-3 text-xs ${isValid ? "text-green-300" : "text-red-300"}`} role="status" aria-live="polite">
          {isValid ? "✓ " : "! "}
          {firstValidationMessage}
        </div>

        <div className="mt-2 text-xs text-gray-400">
          {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
        </div>

        <Handle
          type="source"
          position={Position.Right}
          className="w-3 h-3 bg-orange-500"
          data-output-type="TableSelection"
        />
      </div>

      {isEditorOpen && (
        <Modal
          root={modalRoot ?? undefined}
          aria-labelledby={`edit-xml-file-title-${id}`}
          aria-modal="true"
          onClick={(event) => {
            if (event.target === event.currentTarget) requestClose();
          }}
          onClose={requestClose}
          position="center"
          show={isNodeEditorActive}
          size="5xl"
          explicitClasses={[
            "max-w-5xl!",
            "h-[90vh]!",
            "max-h-[90vh]!",
            "overflow-hidden",
            "first-child-div-second-child-div-flex-grow",
            "first-child-div-flex-col",
          ]}
        >
          <Modal.Header>
            <span id={`edit-xml-file-title-${id}`}>{localized.nodeEditorEditXmlFileTitle || "Edit XML File"}</span>
          </Modal.Header>
          <Modal.Body onWheel={stopWheelPropagation}>
            {isDiscardConfirmationOpen ? (
              <div className="flex min-h-48 flex-col justify-center gap-4" role="alertdialog" aria-live="assertive">
                <h4 className="text-lg font-medium text-white">
                  {localized.nodeEditorEditXmlFileDiscardTitle || "Discard XML edit changes?"}
                </h4>
                <p className="text-sm text-gray-300">
                  {localized.nodeEditorEditXmlFileDiscardMessage ||
                    "Your unsaved XML edit changes will be lost if you close this editor."}
                </p>
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() => setIsDiscardConfirmationOpen(false)}
                    className="rounded-lg bg-gray-600 px-4 py-2 text-sm text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-400"
                  >
                    {localized.nodeEditorEditXmlFileKeepEditing || "Keep editing"}
                  </button>
                  <button
                    type="button"
                    onClick={closeEditorWithoutSaving}
                    className="rounded-lg bg-red-600 px-4 py-2 text-sm text-white hover:bg-red-700 focus:outline-hidden focus:ring-2 focus:ring-red-400"
                  >
                    {localized.nodeEditorEditXmlFileDiscard || "Discard changes"}
                  </button>
                </div>
              </div>
            ) : (
              <div className="space-y-5 text-sm text-gray-100">
                {validationErrors.length > 0 && (
                  <div className="rounded-lg border border-red-500 bg-red-900/30 p-3" role="alert">
                    <p className="font-medium text-red-200">
                      {localized.nodeEditorEditXmlFileValidationInvalid ||
                        "Complete the highlighted fields before saving."}
                    </p>
                    <ul className="mt-1 list-disc space-y-1 pl-5 text-xs text-red-200">
                      {validationErrors.map((error, errorIndex) => (
                        <li key={`${error.code}-${errorIndex}`}>{getEditXmlValidationMessage(error, localized)}</li>
                      ))}
                    </ul>
                  </div>
                )}

                <section aria-labelledby={`edit-xml-file-target-${id}`} className="space-y-3">
                  <h4 id={`edit-xml-file-target-${id}`} className="text-base font-medium text-white">
                    {localized.nodeEditorEditXmlFileTargetLabel || "Target"}
                  </h4>
                  <div className="grid grid-cols-1 gap-3 md:grid-cols-[12rem_1fr]">
                    <label className="flex flex-col gap-1 text-xs text-gray-300">
                      <span>{localized.nodeEditorEditXmlFileTargetMode || "File target"}</span>
                      <select
                        aria-label={localized.nodeEditorEditXmlFileTargetMode || "File target"}
                        value={draft.targetMode}
                        onChange={(event) =>
                          updateDraft((current) => ({
                            ...current,
                            targetMode: event.target.value as EditXmlFileDraft["targetMode"],
                          }))
                        }
                        className="rounded-lg border border-gray-600 bg-gray-800 p-2 text-sm text-white focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                      >
                        <option value="path">{localized.nodeEditorEditXmlFileTargetPath || "Exact path"}</option>
                        <option value="input" disabled={inputType !== "TableSelection"}>
                          {localized.nodeEditorEditXmlFilePreviousOutput || "Previous output"}
                        </option>
                      </select>
                    </label>
                    {draft.targetMode === "path" ? (
                      <label className="flex flex-col gap-1 text-xs text-gray-300">
                        <span>{localized.nodeEditorEditXmlFilePathLabel || "Exact XML path"}</span>
                        <input
                          autoFocus
                          aria-invalid={validationErrors.some((error) => error.code === "pathRequired")}
                          aria-label={localized.nodeEditorEditXmlFilePathLabel || "Exact XML path"}
                          value={draft.filePath}
                          onChange={(event) => updateDraft((current) => ({ ...current, filePath: event.target.value }))}
                          placeholder={localized.nodeEditorEditXmlFilePathPlaceholder || "ui/campaign/objectives.xml"}
                          className="rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-sm text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                        />
                        {validationErrors.some((error) => error.code === "pathRequired") && (
                          <span className="text-xs text-red-300">
                            {localized.nodeEditorEditXmlFilePathRequired || "Enter an exact XML file path."}
                          </span>
                        )}
                      </label>
                    ) : (
                      <div className="rounded-lg border border-gray-600 bg-gray-800 p-2 text-sm text-gray-200">
                        {localized.nodeEditorEditXmlFilePreviousOutput || "Previous output"}
                        {inputType !== "TableSelection" && (
                          <p className="mt-1 text-xs text-red-300">
                            {localized.nodeEditorEditXmlFileInputUnavailable ||
                              "Previous output requires a TableSelection input."}
                          </p>
                        )}
                      </div>
                    )}
                  </div>
                  <label className="flex items-start gap-2 text-xs text-gray-300">
                    <input
                      type="checkbox"
                      checked={draft.ignoreHierarchy}
                      onChange={(event) =>
                        updateDraft((current) => ({ ...current, ignoreHierarchy: event.target.checked }))
                      }
                      className="mt-0.5 h-4 w-4 rounded border-gray-600 bg-gray-800 text-blue-600 focus:ring-blue-500"
                    />
                    <span>
                      {localized.nodeEditorEditXmlFileIgnoreHierarchy || "Ignore hierarchy (start in <components>)"}
                    </span>
                  </label>
                </section>

                <section aria-labelledby={`edit-xml-file-locator-${id}`} className="space-y-3">
                  <div className="flex items-start justify-between gap-3">
                    <div>
                      <h4 id={`edit-xml-file-locator-${id}`} className="text-base font-medium text-white">
                        {localized.nodeEditorEditXmlFileLocatorTitle || "Locator"}
                      </h4>
                      <p className="mt-1 text-xs text-gray-300">
                        {localized.nodeEditorEditXmlFileExactOneHelp ||
                          "The locator must match exactly one element. Each later step searches inside the previous match."}
                      </p>
                    </div>
                  </div>

                  <div className="space-y-3">
                    {draft.locatorSteps.map((step, stepIndex) => {
                      const stepElementError = validationErrors.some(
                        (error) =>
                          (error.code === "elementNameRequired" || error.code === "elementNameInvalid") &&
                          error.stepIndex === stepIndex,
                      );
                      return (
                        <div key={step.id} className="rounded-lg border border-gray-600 bg-gray-800 p-3">
                          <div className="mb-3 flex items-start justify-between gap-3">
                            <div className="min-w-0">
                              <p className="text-xs font-medium text-gray-200">
                                {stepIndex === 0
                                  ? firstLocatorLabel
                                  : localized.nodeEditorEditXmlFileInsidePrevious || "Inside previous match"}
                              </p>
                              <p className="mt-0.5 text-[11px] text-gray-400">
                                {localized.nodeEditorEditXmlFileStep || "Step"} {stepIndex + 1}
                              </p>
                            </div>
                            <button
                              type="button"
                              onClick={() => removeLocatorStep(step.id)}
                              disabled={draft.locatorSteps.length <= 1}
                              aria-label={`${localized.nodeEditorEditXmlFileRemoveStep || "Remove step"} ${stepIndex + 1}`}
                              className="rounded px-2 py-1 text-xs text-red-300 hover:bg-gray-700 hover:text-red-200 disabled:cursor-not-allowed disabled:opacity-40"
                            >
                              {localized.nodeEditorEditXmlFileRemoveStep || "Remove step"}
                            </button>
                          </div>

                          <label className="flex flex-col gap-1 text-xs text-gray-300">
                            <span>{localized.nodeEditorEditXmlFileElementName || "Element name"}</span>
                            <input
                              aria-invalid={stepElementError}
                              aria-label={`${localized.nodeEditorEditXmlFileElementName || "Element name"} ${stepIndex + 1}`}
                              value={step.elementName}
                              onChange={(event) => updateLocatorStep(step.id, { elementName: event.target.value })}
                              placeholder={localized.nodeEditorEditXmlFileElementNamePlaceholder || "*"}
                              className="rounded-lg border border-gray-600 bg-gray-700 p-2 font-mono text-sm text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                            />
                            <span className="text-[11px] text-gray-400">
                              {localized.nodeEditorEditXmlFileElementNameWildcardHelp ||
                                "Wildcard: * matches any element."}
                            </span>
                          </label>
                          {stepElementError && (
                            <p className="mt-1 text-xs text-red-300">
                              {validationErrors.some(
                                (error) => error.code === "elementNameInvalid" && error.stepIndex === stepIndex,
                              )
                                ? localized.nodeEditorEditXmlFileElementNameInvalid || "Enter a valid XML element name."
                                : localized.nodeEditorEditXmlFileElementNameRequired || "Enter an element name."}
                            </p>
                          )}

                          <div className="mt-3 space-y-2">
                            <div className="flex items-center justify-between gap-2">
                              {step.attributes.length > 0 && (
                                <span className="text-xs text-gray-300">
                                  {localized.nodeEditorEditXmlFileLocatorAttributes ||
                                    "Match attributes (all must match)"}
                                  <DeepCloneHelp
                                    text={
                                      localized.nodeEditorEditXmlFileLocatorAttributesTooltip ||
                                      "Each listed name/value pair must match; other attributes are allowed."
                                    }
                                  />
                                </span>
                              )}
                              <button
                                type="button"
                                onClick={() => addLocatorAttribute(step.id)}
                                className="rounded px-2 py-1 text-xs text-blue-300 hover:bg-gray-700 hover:text-blue-200 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                              >
                                + {localized.nodeEditorEditXmlFileAddAttribute || "Add attribute"}
                              </button>
                            </div>
                            {step.attributes.map((attribute, attributeIndex) => {
                              const attributeError = validationErrors.some(
                                (error) =>
                                  (error.code === "locatorAttributeIncomplete" ||
                                    error.code === "locatorAttributeInvalidName" ||
                                    error.code === "locatorAttributeDuplicateName") &&
                                  error.stepIndex === stepIndex &&
                                  error.attributeIndex === attributeIndex,
                              );
                              return (
                                <div key={attribute.id} className="grid grid-cols-[1fr_1fr_auto] items-start gap-2">
                                  <input
                                    aria-label={`${localized.nodeEditorEditXmlFileAttributeName || "Attribute name"} ${stepIndex + 1}.${attributeIndex + 1}`}
                                    aria-invalid={attributeError}
                                    value={attribute.name}
                                    onChange={(event) =>
                                      updateLocatorAttribute(step.id, attribute.id, { name: event.target.value })
                                    }
                                    placeholder={localized.nodeEditorEditXmlFileAttributeName || "name"}
                                    className="rounded-lg border border-gray-600 bg-gray-700 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                                  />
                                  <input
                                    aria-label={`${localized.nodeEditorEditXmlFileAttributeValue || "Attribute value"} ${stepIndex + 1}.${attributeIndex + 1}`}
                                    aria-invalid={attributeError}
                                    value={attribute.value}
                                    onChange={(event) =>
                                      updateLocatorAttribute(step.id, attribute.id, { value: event.target.value })
                                    }
                                    placeholder={localized.nodeEditorEditXmlFileAttributeValue || "value"}
                                    className="rounded-lg border border-gray-600 bg-gray-700 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                                  />
                                  <button
                                    type="button"
                                    onClick={() => removeLocatorAttribute(step.id, attribute.id)}
                                    aria-label={`${localized.nodeEditorEditXmlFileRemoveAttribute || "Remove attribute"} ${stepIndex + 1}.${attributeIndex + 1}`}
                                    className="rounded px-2 py-2 text-xs text-red-300 hover:bg-gray-700 hover:text-red-200 focus:outline-hidden focus:ring-1 focus:ring-red-400"
                                  >
                                    ✕
                                  </button>
                                  {attributeError && (
                                    <p className="col-span-2 text-xs text-red-300">
                                      {validationErrors.some(
                                        (error) =>
                                          error.code === "locatorAttributeInvalidName" &&
                                          error.stepIndex === stepIndex &&
                                          error.attributeIndex === attributeIndex,
                                      )
                                        ? localized.nodeEditorEditXmlFileAttributeNameInvalid ||
                                          "Enter a valid XML attribute name."
                                        : validationErrors.some(
                                              (error) =>
                                                error.code === "locatorAttributeDuplicateName" &&
                                                error.stepIndex === stepIndex &&
                                                error.attributeIndex === attributeIndex,
                                            )
                                          ? localized.nodeEditorEditXmlFileLocatorAttributeDuplicate ||
                                            "Use each locator attribute name only once per step."
                                          : localized.nodeEditorEditXmlFileLocatorAttributeIncomplete ||
                                            "Complete both the attribute name and value."}
                                    </p>
                                  )}
                                </div>
                              );
                            })}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                  <div className="flex justify-center pt-1">
                    <button
                      type="button"
                      onClick={addLocatorStep}
                      className="rounded-lg bg-blue-600 px-3 py-1.5 text-xs text-white hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-400"
                    >
                      + {localized.nodeEditorEditXmlFileAddStep || "Add step"}
                    </button>
                  </div>
                </section>

                <section aria-labelledby={`edit-xml-file-action-${id}`} className="space-y-3">
                  <h4 id={`edit-xml-file-action-${id}`} className="text-base font-medium text-white">
                    {localized.nodeEditorEditXmlFileActionLabel || "Action"}
                  </h4>
                  <label className="flex max-w-sm flex-col gap-1 text-xs text-gray-300">
                    <span>{localized.nodeEditorEditXmlFileAction || "XML action"}</span>
                    <select
                      aria-label={localized.nodeEditorEditXmlFileAction || "XML action"}
                      value={draft.action}
                      onChange={(event) =>
                        updateDraft((current) => ({
                          ...current,
                          action: event.target.value as EditXmlFileDraft["action"],
                        }))
                      }
                      className="rounded-lg border border-gray-600 bg-gray-800 p-2 text-sm text-white focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                    >
                      <option value="setAttributes">
                        {localized.nodeEditorEditXmlFileSetAttributes || "Set attributes"}
                      </option>
                      <option value="editAttributes">
                        {localized.nodeEditorEditXmlFileEditAttributes || "Edit attributes"}
                      </option>
                      <option value="replaceElement">
                        {localized.nodeEditorEditXmlFileReplaceElement || "Replace element"}
                      </option>
                    </select>
                  </label>

                  {draft.action === "setAttributes" ? (
                    <div className="space-y-2 rounded-lg border border-gray-600 bg-gray-800 p-3">
                      <div className="flex items-center justify-between gap-2">
                        <p className="text-xs text-gray-300">
                          {localized.nodeEditorEditXmlFileAttributeEdits || "Attribute edits"}
                        </p>
                        <button
                          type="button"
                          onClick={addAttributeEdit}
                          className="rounded px-2 py-1 text-xs text-blue-300 hover:bg-gray-700 hover:text-blue-200 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                        >
                          + {localized.nodeEditorEditXmlFileAddAttributeEdit || "Add attribute edit"}
                        </button>
                      </div>
                      {draft.attributeEdits.map((edit, editIndex) => {
                        const editError = validationErrors.some(
                          (error) =>
                            (error.code === "setAttributeRequired" ||
                              error.code === "setAttributeInvalidName" ||
                              error.code === "setAttributeDuplicateName") &&
                            error.editIndex === editIndex,
                        );
                        return (
                          <div key={edit.id} className="grid grid-cols-[1fr_1fr_auto] items-start gap-2">
                            <input
                              aria-label={`${localized.nodeEditorEditXmlFileAttributeName || "Attribute name"} ${editIndex + 1}`}
                              aria-invalid={editError}
                              value={edit.name}
                              onChange={(event) => updateAttributeEdit(edit.id, { name: event.target.value })}
                              placeholder={localized.nodeEditorEditXmlFileAttributeName || "name"}
                              className="rounded-lg border border-gray-600 bg-gray-700 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                            />
                            <input
                              aria-label={`${localized.nodeEditorEditXmlFileNewValue || "New value"} ${editIndex + 1}`}
                              aria-invalid={editError}
                              value={edit.newValue}
                              onChange={(event) => updateAttributeEdit(edit.id, { newValue: event.target.value })}
                              placeholder={localized.nodeEditorEditXmlFileNewValue || "new value"}
                              className="rounded-lg border border-gray-600 bg-gray-700 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                            />
                            <button
                              type="button"
                              onClick={() => removeAttributeEdit(edit.id)}
                              aria-label={`${localized.nodeEditorEditXmlFileRemoveAttributeEdit || "Remove attribute edit"} ${editIndex + 1}`}
                              className="rounded px-2 py-2 text-xs text-red-300 hover:bg-gray-700 hover:text-red-200 focus:outline-hidden focus:ring-1 focus:ring-red-400"
                            >
                              ✕
                            </button>
                            {editError && (
                              <p className="col-span-2 text-xs text-red-300">
                                {validationErrors.some(
                                  (error) => error.code === "setAttributeInvalidName" && error.editIndex === editIndex,
                                )
                                  ? localized.nodeEditorEditXmlFileAttributeNameInvalid ||
                                    "Enter a valid XML attribute name."
                                  : validationErrors.some(
                                        (error) =>
                                          error.code === "setAttributeDuplicateName" && error.editIndex === editIndex,
                                      )
                                    ? localized.nodeEditorEditXmlFileAttributeDuplicate ||
                                      "Use each attribute name only once per edit."
                                    : localized.nodeEditorEditXmlFileSetAttributeRequired ||
                                      "Complete the attribute name and new value."}
                              </p>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  ) : draft.action === "editAttributes" ? (
                    <div className="space-y-2 rounded-lg border border-gray-600 bg-gray-800 p-3">
                      <div className="flex items-start justify-between gap-2">
                        <div>
                          <p className="text-xs text-gray-300">
                            {localized.nodeEditorEditXmlFileAttributeEdits || "Attribute edits"}
                          </p>
                          <p className="mt-1 text-[11px] text-gray-400">
                            {localized.nodeEditorEditXmlFileEditAttributesHelp ||
                              "Edit an existing attribute. Literal and regex replacements keep all unmatched text; formulas use x as the original numeric value."}
                          </p>
                        </div>
                        <button
                          type="button"
                          onClick={addAttributeEdit}
                          className="shrink-0 rounded px-2 py-1 text-xs text-blue-300 hover:bg-gray-700 hover:text-blue-200 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                        >
                          + {localized.nodeEditorEditXmlFileAddAttributeEdit || "Add attribute edit"}
                        </button>
                      </div>
                      {draft.attributeEdits.map((edit, editIndex) => {
                        const operation: XmlAttributeEditOperation = edit.operation || "replace";
                        const editError = validationErrors.some(
                          (error) =>
                            (error.code === "editAttributeRequired" ||
                              error.code === "editAttributeInvalidName" ||
                              error.code === "editAttributeDuplicateName" ||
                              error.code === "editAttributeInvalidRegex") &&
                            error.editIndex === editIndex,
                        );
                        const matchLabel =
                          operation === "regexReplace"
                            ? localized.nodeEditorEditXmlFileRegexPattern || "Regex pattern"
                            : localized.nodeEditorEditXmlFileMatchText || "Match text";
                        const valueLabel =
                          operation === "formula"
                            ? localized.nodeEditorEditXmlFileFormula || "Formula"
                            : operation === "regexReplace"
                              ? localized.nodeEditorEditXmlFileReplacementValue || "Replacement"
                              : localized.nodeEditorEditXmlFileNewValue || "New value";
                        return (
                          <div key={edit.id} className="space-y-2 rounded border border-gray-600 bg-gray-700 p-2">
                            <div className="grid grid-cols-[1fr_10rem_auto] items-start gap-2">
                              <input
                                aria-label={`${localized.nodeEditorEditXmlFileAttributeName || "Attribute name"} ${editIndex + 1}`}
                                aria-invalid={editError}
                                value={edit.name}
                                onChange={(event) => updateAttributeEdit(edit.id, { name: event.target.value })}
                                placeholder={localized.nodeEditorEditXmlFileAttributeName || "name"}
                                className="rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                              />
                              <select
                                aria-label={`${localized.nodeEditorEditXmlFileAttributeOperation || "Edit operation"} ${editIndex + 1}`}
                                value={operation}
                                onChange={(event) =>
                                  updateAttributeEdit(edit.id, {
                                    operation: event.target.value as XmlAttributeEditOperation,
                                  })
                                }
                                className="rounded-lg border border-gray-600 bg-gray-800 p-2 text-xs text-white focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                              >
                                <option value="replace">
                                  {localized.nodeEditorEditXmlFileReplaceText || "replace"}
                                </option>
                                <option value="regexReplace">
                                  {localized.nodeEditorEditXmlFileRegexReplace || "regex replace"}
                                </option>
                                <option value="formula">{localized.nodeEditorEditXmlFileFormula || "formula"}</option>
                              </select>
                              <button
                                type="button"
                                onClick={() => removeAttributeEdit(edit.id)}
                                aria-label={`${localized.nodeEditorEditXmlFileRemoveAttributeEdit || "Remove attribute edit"} ${editIndex + 1}`}
                                className="rounded px-2 py-2 text-xs text-red-300 hover:bg-gray-600 hover:text-red-200 focus:outline-hidden focus:ring-1 focus:ring-red-400"
                              >
                                ✕
                              </button>
                            </div>
                            {operation === "formula" ? (
                              <label className="flex flex-col gap-1 text-xs text-gray-300">
                                <span>{valueLabel}</span>
                                <input
                                  aria-label={`${valueLabel} ${editIndex + 1}`}
                                  aria-invalid={editError}
                                  value={edit.newValue}
                                  onChange={(event) => updateAttributeEdit(edit.id, { newValue: event.target.value })}
                                  placeholder={localized.nodeEditorEditXmlFileFormulaPlaceholder || "x * 2"}
                                  className="rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                                />
                                <span className="text-[11px] text-gray-400">
                                  {localized.nodeEditorEditXmlFileFormulaHelp ||
                                    "x is the original numeric attribute value."}
                                </span>
                              </label>
                            ) : (
                              <div className="grid grid-cols-[1fr_1fr] items-start gap-2">
                                <label className="flex flex-col gap-1 text-xs text-gray-300">
                                  <span>{matchLabel}</span>
                                  <input
                                    aria-label={`${matchLabel} ${editIndex + 1}`}
                                    aria-invalid={editError}
                                    value={edit.match || ""}
                                    onChange={(event) => updateAttributeEdit(edit.id, { match: event.target.value })}
                                    placeholder={
                                      operation === "regexReplace"
                                        ? localized.nodeEditorEditXmlFileRegexPatternPlaceholder || "(capture)-(group)"
                                        : localized.nodeEditorEditXmlFileMatchTextPlaceholder || "text to replace"
                                    }
                                    className="rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                                  />
                                </label>
                                <label className="flex flex-col gap-1 text-xs text-gray-300">
                                  <span>{valueLabel}</span>
                                  <input
                                    aria-label={`${valueLabel} ${editIndex + 1}`}
                                    value={edit.newValue}
                                    onChange={(event) => updateAttributeEdit(edit.id, { newValue: event.target.value })}
                                    placeholder={
                                      operation === "regexReplace"
                                        ? localized.nodeEditorEditXmlFileRegexReplacementPlaceholder ||
                                          "new text using $1 or $<name>..."
                                        : localized.nodeEditorEditXmlFileNewValuePlaceholder || "new value"
                                    }
                                    className="rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-xs text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                                  />
                                </label>
                              </div>
                            )}
                            {editError && (
                              <p className="text-xs text-red-300">
                                {validationErrors.some(
                                  (error) =>
                                    error.code === "editAttributeInvalidRegex" && error.editIndex === editIndex,
                                )
                                  ? localized.nodeEditorEditXmlFileInvalidRegex || "Enter a valid regular expression."
                                  : validationErrors.some(
                                        (error) =>
                                          error.code === "editAttributeInvalidName" && error.editIndex === editIndex,
                                      )
                                    ? localized.nodeEditorEditXmlFileAttributeNameInvalid ||
                                      "Enter a valid XML attribute name."
                                    : validationErrors.some(
                                          (error) =>
                                            error.code === "editAttributeDuplicateName" &&
                                            error.editIndex === editIndex,
                                        )
                                      ? localized.nodeEditorEditXmlFileAttributeDuplicate ||
                                        "Use each attribute name only once per edit."
                                      : localized.nodeEditorEditXmlFileEditAttributeRequired ||
                                        "Complete the attribute name and match or formula."}
                              </p>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  ) : (
                    <label className="flex flex-col gap-1 text-xs text-gray-300">
                      <span>{localized.nodeEditorEditXmlFileReplacementXml || "Replacement XML"}</span>
                      <textarea
                        aria-label={localized.nodeEditorEditXmlFileReplacementXml || "Replacement XML"}
                        aria-invalid={validationErrors.some(
                          (error) => error.code === "replacementRequired" || error.code === "replacementInvalid",
                        )}
                        value={draft.replacementXml}
                        onChange={(event) =>
                          updateDraft((current) => ({ ...current, replacementXml: event.target.value }))
                        }
                        placeholder={localized.nodeEditorEditXmlFileReplacementPlaceholder || "<element />"}
                        rows={8}
                        className="w-full rounded-lg border border-gray-600 bg-gray-800 p-2 font-mono text-sm text-white placeholder-gray-500 focus:border-blue-400 focus:outline-hidden focus:ring-1 focus:ring-blue-400"
                      />
                      {validationErrors.some(
                        (error) => error.code === "replacementRequired" || error.code === "replacementInvalid",
                      ) && (
                        <span className="text-xs text-red-300">
                          {validationErrors.some((error) => error.code === "replacementInvalid")
                            ? localized.nodeEditorEditXmlFileReplacementInvalid || "Enter one well-formed XML element."
                            : localized.nodeEditorEditXmlFileReplacementRequired || "Enter replacement XML."}
                        </span>
                      )}
                    </label>
                  )}
                </section>
              </div>
            )}
          </Modal.Body>
          {!isDiscardConfirmationOpen && (
            <Modal.Footer>
              <button
                type="button"
                onClick={requestClose}
                className="rounded-lg bg-gray-600 px-4 py-2 text-sm text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-400"
              >
                {localized.nodeEditorEditXmlFileCancel || localized.cancel || "Cancel"}
              </button>
              <button
                type="button"
                onClick={handleDone}
                disabled={!isValid}
                className="rounded-lg bg-blue-600 px-4 py-2 text-sm font-medium text-white hover:bg-blue-700 focus:outline-hidden focus:ring-2 focus:ring-blue-400 disabled:cursor-not-allowed disabled:opacity-50"
              >
                {localized.nodeEditorEditXmlFileDone || "Done"}
              </button>
            </Modal.Footer>
          )}
        </Modal>
      )}
    </>
  );
};

export const PackFileOperationsNode: React.FC<{ data: PackFileOperationsNodeData; id: string }> = ({ data, id }) => {
  const localized = useLocalizations();
  const [operations, setOperations] = useState<PackFileOperationRuleData[]>(data.fileOperations || []);

  React.useEffect(() => {
    if (data.fileOperations !== undefined && JSON.stringify(data.fileOperations) !== JSON.stringify(operations)) {
      setOperations(data.fileOperations);
    }
  }, [data.fileOperations]);

  React.useEffect(() => {
    dispatchNodeDataUpdate(data, {
      nodeId: id,
      fileOperations: operations as unknown as Record<string, unknown>[],
    });
  }, [operations, id]);

  const addOperation = () =>
    setOperations([
      ...operations,
      {
        id: `op_${Date.now()}`,
        operation: "copy",
        targetMatch: "name",
        target: "",
        destination: "",
        overwrite: true,
      },
    ]);
  const updateOperation = (operationId: string, updates: Partial<PackFileOperationRuleData>) =>
    setOperations(operations.map((rule) => (rule.id === operationId ? { ...rule, ...updates } : rule)));

  return (
    <div className="bg-gray-700 border-2 border-indigo-500 rounded-lg p-4 min-w-[320px] max-w-[400px]">
      <Handle type="target" position={Position.Left} className="w-3 h-3 bg-blue-500" data-input-type="PackFiles" />

      <div className="flex items-center justify-between mb-3">
        <div className="text-sm font-bold text-white">
          {localized.nodeEditorPackFileOperationsTitle || "Move Or Copy Files"}
          <DeepCloneHelp
            text={
              localized.nodeEditorPackFileOperationsTooltip ||
              "Copies, moves, renames or deletes files, writing out a copy of the pack with the changes applied.\n\n" +
                "Given packs, each pack a rule changes is carried into the output pack with the operations applied - so a deleted file is simply not in the copy. A pack no rule touches is left alone entirely.\n\n" +
                "The original pack is never edited. A replacement output keeps the original pack's file name. When the game starts it loads the output pack in place of the pack that was copied, so removals and renames take effect. Running manually writes the pack to data/ and you disable the original yourself.\n\n" +
                "Given files from an earlier node it works on those and passes the rest along.\n\n" +
                "Rename changes the file name and keeps the folder. Move and copy take a whole path, and accept {name}, {dir} and, when targeting by regex, the capture groups as $1."
            }
          />
        </div>
        <button
          onClick={addOperation}
          className="text-xs bg-indigo-600 hover:bg-indigo-700 text-white px-2 py-1 rounded"
        >
          + {localized.add || "Add"}
        </button>
      </div>

      <div className="space-y-2 max-h-80 overflow-y-auto scrollable-node-content" onWheel={stopWheelPropagation}>
        {operations.length === 0 ? (
          <div className="text-xs text-gray-500">
            {localized.nodeEditorPackFileOperationsEmpty || "No operations; files pass through unchanged"}
          </div>
        ) : (
          operations.map((rule) => (
            <div key={rule.id} className="bg-gray-800 p-2 rounded border border-gray-600">
              <div className="flex items-center gap-1 mb-1">
                <select
                  value={rule.operation}
                  onChange={(event) =>
                    updateOperation(rule.id, {
                      operation: event.target.value as PackFileOperationRuleData["operation"],
                    })
                  }
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                >
                  <option value="copy">{localized.nodeEditorPackFileCopy || "copy"}</option>
                  <option value="move">{localized.nodeEditorPackFileMove || "move"}</option>
                  <option value="rename">{localized.nodeEditorPackFileRename || "rename"}</option>
                  <option value="delete">{localized.nodeEditorPackFileDelete || "delete"}</option>
                </select>
                <select
                  value={rule.targetMatch}
                  onChange={(event) =>
                    updateOperation(rule.id, {
                      targetMatch: event.target.value as PackFileOperationRuleData["targetMatch"],
                    })
                  }
                  className="p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded"
                >
                  <option value="name">{localized.nodeEditorEditTextFileByName || "name"}</option>
                  <option value="path">{localized.nodeEditorEditTextFileByPath || "path"}</option>
                  <option value="regex">{localized.nodeEditorEditTextFileByRegex || "regex"}</option>
                </select>
                <button
                  onClick={() => setOperations(operations.filter((candidate) => candidate.id !== rule.id))}
                  className="text-xs text-red-400 hover:text-red-300"
                >
                  ✕
                </button>
              </div>

              <input
                type="text"
                value={rule.target}
                onChange={(event) => updateOperation(rule.id, { target: event.target.value })}
                placeholder={localized.nodeEditorPackFileSourcePlaceholder || "file to act on..."}
                className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1 font-mono"
              />

              {targetHasPathButMatchesName(rule.targetMatch, rule.target) && (
                <div className="text-xs text-amber-400 mb-1">
                  {localized.nodeEditorTargetNameHasPath ||
                    "Matching by name compares only the file name, so a path never matches. Switch to path or drop the folders."}
                </div>
              )}

              {rule.operation !== "delete" && (
                <>
                  <input
                    type="text"
                    value={rule.destination || ""}
                    onChange={(event) => updateOperation(rule.id, { destination: event.target.value })}
                    placeholder={
                      rule.operation === "rename"
                        ? localized.nodeEditorPackFileNewNamePlaceholder || "new file name..."
                        : localized.nodeEditorPackFileNewPathPlaceholder || "new path..."
                    }
                    className="w-full p-1 text-xs bg-gray-700 text-white border border-gray-600 rounded mb-1 font-mono"
                  />
                  <label className="flex items-center gap-2 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={rule.overwrite !== false}
                      onChange={(event) => updateOperation(rule.id, { overwrite: event.target.checked })}
                      className="w-3 h-3"
                    />
                    <span className="text-xs text-gray-300">
                      {localized.nodeEditorPackFileOverwrite || "overwrite a file already there"}
                    </span>
                  </label>
                </>
              )}

              <label className="flex items-center gap-2 cursor-pointer">
                <input
                  type="checkbox"
                  checked={rule.required === true}
                  onChange={(event) => updateOperation(rule.id, { required: event.target.checked })}
                  className="w-3 h-3"
                />
                <span className="text-xs text-gray-300">
                  {localized.nodeEditorEditTextFileRequired || "report if it matches nothing at game start"}
                </span>
              </label>
            </div>
          ))
        )}
      </div>

      <div className="mt-2 text-xs text-gray-400">
        {localized.nodeEditorOutput || "Output:"} {localized.nodeEditorTableSelection || "TableSelection"}
      </div>

      <Handle
        type="source"
        position={Position.Right}
        className="w-3 h-3 bg-orange-500"
        data-output-type="TableSelection"
      />
    </div>
  );
};
