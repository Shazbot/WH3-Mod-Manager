import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AmendedSchemaField } from "../../../packFileTypes";
import { parseGameText } from "../../skillsViewer/GameText";
import { matchRows, parseRowFilter } from "./rowTextFilter";
import type { TableActionTarget, TableFeature, TableFeatureContext, TableMenuItem } from "./types";

const FILTER_DEBOUNCE_MS = 250;
/** Long enough for an edit to be staged in the backend, which answers from the staged table. */
const NAMES_REFRESH_MS = 500;
const MAX_NOTE_LENGTH = 60;

interface RowNames {
  tableKey: string;
  names: Record<string, string>;
  hasVanillaTexts: boolean;
  /** The key column when the names were asked for: a row whose key is another one by now has lost its name. */
  keyValues: string[];
}

const toPlainName = (text: string): string =>
  parseGameText(text)
    .map((run) => (run.isBreak ? " " : (run.text ?? "")))
    .join("")
    .replace(/\s+/g, " ")
    .trim();

const shorten = (name: string): string => {
  const characters = Array.from(name);
  if (characters.length <= MAX_NOTE_LENGTH) return name;
  return `${characters
    .slice(0, MAX_NOTE_LENGTH - 1)
    .join("")
    .trimEnd()}…`;
};

/** The column the names are shown in. Only text columns can show a note. */
const getNameColumn = (context: TableFeatureContext): number => {
  const { fields } = context.schema;
  const isText = (col: number) => context.prepared.columns[col]?.type === "text";
  const referenced = context.keyColumnNames
    .map((name) => fields.findIndex((field) => field.name === name))
    .find((col) => col !== -1 && isText(col));
  return referenced ?? fields.findIndex((field, col) => field.is_key && isText(col));
};

/** Duplicates rows, filters across columns and shows localised names. */
export const useRowTools = (context: TableFeatureContext | undefined): TableFeature => {
  const [filterInput, setFilterInput] = useState("");
  const [filterText, setFilterText] = useState("");
  const [isShowingNames, setIsShowingNames] = useState(false);
  const [rowNames, setRowNames] = useState<RowNames | undefined>(undefined);
  const [namesError, setNamesError] = useState<{ tableKey: string; message: string } | undefined>(undefined);
  const requestedTableKeyRef = useRef<string | undefined>(undefined);
  const isDuplicatingRef = useRef(false);

  const prepared = context?.prepared;
  const packFile = context?.packFile;
  const packPath = context?.packPath;
  const filePath = context?.packedFilePath;
  const table = context?.selection.dbName;
  const canEdit = context?.canEdit;
  const localized = context?.localized;
  const applyEdits = context?.applyEdits;
  const revealColumn = context?.revealColumn;
  const tableKey = context && `${packPath}|${filePath}`;

  // A filter belongs to the table it was typed for. Without a table (a flow is open) it waits for that table's return.
  const [filteredTableKey, setFilteredTableKey] = useState(tableKey);
  if (tableKey && tableKey !== filteredTableKey) {
    setFilteredTableKey(tableKey);
    setFilterInput("");
    setFilterText("");
  }

  useEffect(() => {
    const timer = setTimeout(() => setFilterText(filterInput), FILTER_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [filterInput]);

  const clearRowFilter = useCallback(() => {
    setFilterInput("");
    setFilterText("");
  }, []);

  const matches = useMemo(() => {
    if (!prepared) return undefined;
    const terms = parseRowFilter(filterText, prepared.columnHeaders);
    return terms.length > 0 ? matchRows(terms, prepared.lowerCaseColumnValues, prepared.data.length) : undefined;
  }, [filterText, prepared]);

  const rowFilter = useMemo(() => matches && ((row: number) => matches.rows[row] === 1), [matches]);

  const hasLocalisedFields = (context?.schema.localised_fields?.length ?? 0) > 0;
  const nameColumn = useMemo(() => (context ? getNameColumn(context) : -1), [context]);
  const canShowNames = hasLocalisedFields && nameColumn !== -1;
  const keyValues = prepared?.lowerCaseColumnValues[nameColumn];

  useEffect(() => {
    if (!isShowingNames) {
      requestedTableKeyRef.current = undefined;
      return;
    }
    if (!canShowNames || !tableKey || !packPath || !filePath || !table || !packFile || !keyValues) return;

    let isCurrent = true;
    const load = async () => {
      const answer = await window.api?.runDbTableTool("rowNames", packPath, { table, filePath });
      if (!isCurrent || !answer) return;
      setRowNames({ ...answer, tableKey, keyValues });
      setNamesError(undefined);
    };
    const delay = requestedTableKeyRef.current === tableKey ? NAMES_REFRESH_MS : 0;
    requestedTableKeyRef.current = tableKey;
    const timer = setTimeout(() => {
      load().catch((error: unknown) => {
        if (!isCurrent) return;
        setNamesError({ tableKey, message: error instanceof Error ? error.message : String(error) });
      });
    }, delay);
    return () => {
      isCurrent = false;
      clearTimeout(timer);
    };
  }, [canShowNames, filePath, isShowingNames, keyValues, packFile, packPath, table, tableKey]);

  const shownNames = isShowingNames && canShowNames && rowNames?.tableKey === tableKey ? rowNames : undefined;

  const getName = useCallback(
    (row: number, col: number): string | undefined => {
      if (!shownNames || col !== nameColumn || shownNames.keyValues[row] !== keyValues?.[row]) return undefined;
      const text = shownNames.names[row];
      return text ? toPlainName(text) || undefined : undefined;
    },
    [keyValues, nameColumn, shownNames],
  );

  const getCellNote = useCallback(
    (row: number, col: number) => {
      const name = getName(row, col);
      return name && shorten(name);
    },
    [getName],
  );

  const getCellTooltip = useCallback(
    (row: number, col: number) => {
      const name = getName(row, col);
      return name && shorten(name) !== name ? name : undefined;
    },
    [getName],
  );

  const duplicateRows = useCallback(
    async (rows: number[]) => {
      // Each edit starts from the table on screen: a second one before the first is stored would replace it.
      if (!prepared || !applyEdits || rows.length === 0 || isDuplicatingRef.current) return;
      isDuplicatingRef.current = true;
      const copies = rows.map((row) => structuredClone(prepared.chunkedTable[row]) as AmendedSchemaField[]);
      const release = () => {
        isDuplicatingRef.current = false;
      };
      await applyEdits({ insertRows: { at: rows[rows.length - 1] + 1, rows: copies } }).then(release, release);
    },
    [applyEdits, prepared],
  );

  const getMenuItems = useCallback(
    (target: TableActionTarget): TableMenuItem[] => {
      const rows = target.selectedRows;
      if (!canEdit || rows.length === 0) return [];
      const label =
        rows.length === 1
          ? localized?.viewerDuplicateRow || "Duplicate row, same key (Ctrl/Cmd+D)"
          : (localized?.viewerDuplicateRows || "Duplicate {{count}} rows, same keys (Ctrl/Cmd+D)").replace(
              "{{count}}",
              String(rows.length),
            );
      return [{ id: "duplicateRows", label, group: "edit", onSelect: () => void duplicateRows(rows) }];
    },
    [canEdit, duplicateRows, localized],
  );

  const onKeyDown = useCallback(
    (event: React.KeyboardEvent, target: TableActionTarget | undefined): boolean => {
      const isDuplicate =
        (event.ctrlKey || event.metaKey) && !event.shiftKey && !event.altKey && event.key.toLowerCase() === "d";
      if (!isDuplicate || !canEdit || !target || target.selectedRows.length === 0) return false;
      if (!event.repeat) void duplicateRows(target.selectedRows);
      return true;
    },
    [canEdit, duplicateRows],
  );

  const rowCount = prepared?.data.length ?? 0;
  const error = isShowingNames && namesError?.tableKey === tableKey ? namesError?.message : undefined;
  const isMissingVanillaTexts = shownNames?.hasVanillaTexts === false;

  const toolbar = useMemo(() => {
    if (!localized) return undefined;
    const namesTitle = canShowNames
      ? localized.viewerShowNamesTitle || "Show each row's in-game name after its key"
      : localized.viewerShowNamesUnavailable || "This table has no localised names";
    const namesProblem = error
      ? (localized.viewerShowNamesFailed || "Could not load the names: {{error}}").replace("{{error}}", error)
      : isMissingVanillaTexts
        ? localized.viewerShowNamesNoVanilla || "The game's own names could not be loaded"
        : undefined;
    const filterLabel = localized.viewerFilterAllColumns || "Filter all columns";
    return (
      <>
        <input
          value={filterInput}
          placeholder={filterLabel}
          aria-label={filterLabel}
          title={
            localized.viewerFilterAllColumnsTitle ||
            'Shows rows that contain every term. "two words" keeps a phrase together, column:term looks in one column, -term excludes.'
          }
          onChange={(event) => setFilterInput(event.target.value)}
          className="bg-gray-50 w-48 border border-gray-300 text-gray-900 text-sm rounded-lg focus:ring-blue-500 focus:border-blue-500 block px-2 py-1 dark:bg-gray-700 dark:border-gray-600 dark:placeholder-gray-400 dark:text-white dark:focus:ring-blue-500 dark:focus:border-blue-500 focus:outline-hidden"
        />
        {matches && (
          <span className="text-sm text-gray-300 whitespace-nowrap" role="status">
            {(localized.viewerFilterMatchCount || "{{count}} of {{total}} rows")
              .replace("{{count}}", matches.count.toLocaleString())
              .replace("{{total}}", rowCount.toLocaleString())}
          </span>
        )}
        <button
          type="button"
          onClick={() => {
            // The key can be far to the right, and the button would then seem to do nothing.
            if (!isShowingNames) revealColumn?.(nameColumn);
            setIsShowingNames(!isShowingNames);
          }}
          disabled={!canShowNames}
          aria-pressed={isShowingNames && canShowNames}
          title={namesTitle}
          className={
            "px-2 py-1 text-sm rounded border disabled:opacity-50 disabled:cursor-not-allowed " +
            (isShowingNames && canShowNames
              ? "bg-blue-700 border-blue-500 text-white hover:bg-blue-600"
              : "bg-gray-700 border-gray-600 text-gray-200 enabled:hover:bg-gray-600")
          }
        >
          {localized.viewerShowNames || "Show names"}
        </button>
        {namesProblem && <span className="text-sm text-red-400">{namesProblem}</span>}
      </>
    );
  }, [
    canShowNames,
    error,
    filterInput,
    isMissingVanillaTexts,
    isShowingNames,
    localized,
    matches,
    nameColumn,
    revealColumn,
    rowCount,
  ]);

  return useMemo(
    () => ({
      id: "rowTools",
      rowFilter,
      clearRowFilter,
      getCellNote: shownNames && getCellNote,
      getCellTooltip: shownNames && getCellTooltip,
      getMenuItems,
      onKeyDown,
      toolbar,
    }),
    [clearRowFilter, getCellNote, getCellTooltip, getMenuItems, onKeyDown, rowFilter, shownNames, toolbar],
  );
};
