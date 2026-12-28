import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { setViewerTableOptions } from "../../../appSlice";
import { useAppDispatch, useAppSelector } from "../../../hooks";
import type { AmendedSchemaField } from "../../../packFileTypes";
import { parseGameText } from "../../skillsViewer/GameText";
import { TableOptionCheckbox } from "../TableOptionsMenu";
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
  const dispatch = useAppDispatch();
  const isShowingNames = useAppSelector((state) => state.app.isViewerShowingNames);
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
        {namesProblem && <span className="text-sm text-red-400">{namesProblem}</span>}
      </>
    );
  }, [error, filterInput, isMissingVanillaTexts, localized, matches, rowCount]);

  const options = useMemo(() => {
    if (!localized) return undefined;
    return (
      <TableOptionCheckbox
        label={localized.viewerShowNames || "Show names"}
        title={localized.viewerShowNamesTitle || "Show each row's in-game name after its key"}
        // One setting for every table, so it can be changed here too, where it has nothing to show.
        note={canShowNames ? undefined : localized.viewerShowNamesUnavailable || "This table has no localised names"}
        checked={isShowingNames}
        onChange={(isViewerShowingNames) => {
          // The key can be far to the right, and the option would then seem to do nothing.
          if (isViewerShowingNames && canShowNames) revealColumn?.(nameColumn);
          dispatch(setViewerTableOptions({ isViewerShowingNames }));
        }}
      />
    );
  }, [canShowNames, dispatch, isShowingNames, localized, nameColumn, revealColumn]);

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
      options,
    }),
    [clearRowFilter, getCellNote, getCellTooltip, getMenuItems, onKeyDown, options, rowFilter, shownNames, toolbar],
  );
};
