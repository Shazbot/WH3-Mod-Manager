import { useCallback, useMemo, useState } from "react";

import type { FindReferencesArgs } from "../../../dbTableTools/references";
import { runGuarded } from "../../../utility/runGuarded";
import FindReferencesPanel, { type ReferenceSearch } from "./FindReferencesPanel";
import type { TableActionTarget, TableFeature, TableFeatureContext } from "./types";

const FEATURE_ID = "references";
const MAX_LABEL_KEY_LENGTH = 40;

const shortenKey = (key: string) =>
  key.length > MAX_LABEL_KEY_LENGTH ? `${key.slice(0, MAX_LABEL_KEY_LENGTH - 1)}…` : key;

/** The keys a cell stands for, most specific first: its own, the one it points at, else the key of its row. */
const getSearchableKeys = (context: TableFeatureContext, { row, col }: TableActionTarget): FindReferencesArgs[] => {
  const { keyColumnNames, prepared, schema, selection } = context;
  const keyAt = (keyCol: number, table: string, column: string): FindReferencesArgs[] => {
    // An empty optional cell shows as empty but resolves to "0".
    const isEmpty = String(prepared.data[row]?.[String(keyCol)] ?? "") === "";
    const value = prepared.chunkedTable[row]?.[keyCol]?.resolvedKeyValue;
    return isEmpty || !value ? [] : [{ table, column, value }];
  };

  const field = schema.fields[col];
  const isKeyCell = !!field && keyColumnNames.includes(field.name);
  const [referencedTable, referencedColumn] = field?.is_reference ?? [];

  const keys: FindReferencesArgs[] = [];
  if (isKeyCell) keys.push(...keyAt(col, selection.dbName, field.name));
  if (referencedTable && referencedColumn) keys.push(...keyAt(col, referencedTable, referencedColumn));
  if (!isKeyCell) {
    const keyCol = schema.fields.findIndex((candidate) => keyColumnNames.includes(candidate.name));
    if (keyCol !== -1) keys.push(...keyAt(keyCol, selection.dbName, schema.fields[keyCol].name));
  }
  // A cell can reference a row of its own table, even its own row.
  return keys.filter(
    (key, index) =>
      keys.findIndex(
        (other) => other.table === key.table && other.column === key.column && other.value === key.value,
      ) === index,
  );
};

/** Finds the rows that reference a key. */
export const useFindReferences = (context: TableFeatureContext | undefined): TableFeature => {
  // Held here and not in the panel: opening a result switches the table, and the panel can be unmounted meanwhile.
  const [search, setSearch] = useState<ReferenceSearch | undefined>(undefined);
  const [collapsedTables, setCollapsedTables] = useState<string[]>([]);
  const [openedKey, setOpenedKey] = useState<string | undefined>(undefined);

  const packPath = context?.packPath;
  const localized = context?.localized;
  const openTableRow = context?.openTableRow;
  const setActivePanelId = context?.setActivePanelId;

  const findReferences = useCallback(
    (query: FindReferencesArgs) => {
      if (!packPath) return;
      setSearch({ query, status: "loading" });
      setCollapsedTables([]);
      setOpenedKey(undefined);
      setActivePanelId?.(FEATURE_ID);
      // The query object identifies the search: an answer to an older one is dropped.
      const finish = (next: ReferenceSearch) => setSearch((current) => (current?.query === query ? next : current));
      void runGuarded(
        async () => {
          const result = await window.api?.runDbTableTool("findReferences", packPath, query);
          finish(result ? { query, status: "done", result } : { query, status: "error" });
        },
        {
          onError: (error) =>
            finish({ query, status: "error", message: error instanceof Error ? error.message : String(error) }),
        },
      );
    },
    [packPath, setActivePanelId],
  );

  const toggleTable = useCallback((table: string) => {
    setCollapsedTables((current) =>
      current.includes(table) ? current.filter((collapsed) => collapsed !== table) : [...current, table],
    );
  }, []);

  const close = useCallback(() => {
    setSearch(undefined);
    setActivePanelId?.(undefined);
  }, [setActivePanelId]);

  const panel = useMemo(
    () =>
      search && (
        <FindReferencesPanel
          search={search}
          collapsedTables={collapsedTables}
          openedKey={openedKey}
          onToggleTable={toggleTable}
          onOpenMatch={(key, match) => {
            setOpenedKey(key);
            openTableRow?.({
              packPath: match.packPath,
              filePath: match.filePath,
              rowIndex: match.rowIndex,
              columnName: match.columnName,
            });
          }}
          onClose={close}
        />
      ),
    [close, collapsedTables, openTableRow, openedKey, search, toggleTable],
  );

  const getMenuItems = useMemo<TableFeature["getMenuItems"]>(() => {
    if (!context) return undefined;
    return (target) =>
      getSearchableKeys(context, target).map((query) => {
        const label =
          query.table === context.selection.dbName
            ? localized?.viewerFindReferences || "Find references to {{value}}"
            : localized?.viewerFindReferencesInTable || "Find references to {{value}} ({{table}})";
        return {
          id: `find-references:${query.table}:${query.column}:${query.value}`,
          // Replacer functions: a key may contain `$&` and the like.
          label: label
            .replace("{{table}}", () => query.table.replace(/_tables$/, ""))
            .replace("{{value}}", () => shortenKey(query.value)),
          group: "inspect",
          onSelect: () => findReferences(query),
        };
      });
  }, [context, findReferences, localized]);

  const onKeyDown = useMemo<TableFeature["onKeyDown"]>(() => {
    if (!context) return undefined;
    return (event, target) => {
      if (event.key !== "F12" || !event.shiftKey || event.ctrlKey || event.metaKey || event.altKey || !target) {
        return false;
      }
      const query = getSearchableKeys(context, target)[0];
      if (!query) return false;
      findReferences(query);
      return true;
    };
  }, [context, findReferences]);

  return useMemo(() => ({ id: FEATURE_ID, getMenuItems, onKeyDown, panel }), [getMenuItems, onKeyDown, panel]);
};
