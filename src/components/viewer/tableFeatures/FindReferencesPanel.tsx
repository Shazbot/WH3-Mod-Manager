import { memo, useContext, useMemo, useState } from "react";
import { FontAwesomeIcon } from "@fortawesome/react-fontawesome";
import { faChevronDown, faChevronRight, faXmark } from "@fortawesome/free-solid-svg-icons";
import { AutoSizer, List, type ListRowProps } from "react-virtualized";

import type { FindReferencesArgs, FindReferencesResult, ReferenceMatch } from "../../../dbTableTools/references";
import localizationContext from "../../../localizationContext";

export type ReferenceSearch = { query: FindReferencesArgs } & (
  | { status: "loading" }
  | { status: "error"; message?: string }
  | { status: "done"; result: FindReferencesResult }
);

interface FindReferencesPanelProps {
  search: ReferenceSearch;
  collapsedTables: string[];
  /** The result opened last. It stays marked, and is scrolled to when the panel appears again. */
  openedKey: string | undefined;
  onToggleTable: (table: string) => void;
  onOpenMatch: (key: string, match: ReferenceMatch) => void;
  onClose: () => void;
}

/** One rendered line. The groups are flattened so they can go through a windowed list. */
type PanelRow =
  | { type: "table"; key: string; table: string; total: number; isCollapsed: boolean }
  | { type: "match"; key: string; match: ReferenceMatch };

const TABLE_ROW_HEIGHT = 32;
const MATCH_ROW_HEIGHT = 28;

const shortFileName = (filePath: string) => filePath.split(/[\\/]/).pop() || filePath;

const FindReferencesPanel = memo(
  ({ search, collapsedTables, openedKey, onToggleTable, onOpenMatch, onClose }: FindReferencesPanelProps) => {
    const localized: Record<string, string> = useContext(localizationContext);
    // Only for the first render: afterwards the list must stay where the user scrolled it.
    const [scrollToKey, setScrollToKey] = useState(openedKey);

    const result = search.status === "done" ? search.result : undefined;
    const rows = useMemo<PanelRow[]>(
      () =>
        (result?.tables ?? []).flatMap(({ table, total, matches }) => {
          const isCollapsed = collapsedTables.includes(table);
          const header: PanelRow = { type: "table", key: table, table, total, isCollapsed };
          if (isCollapsed) return [header];
          return [
            header,
            ...matches.map((match, index): PanelRow => ({ type: "match", key: `${table}|${index}`, match })),
          ];
        }),
      [collapsedTables, result],
    );
    const listedCount = (result?.tables ?? []).reduce((count, table) => count + table.matches.length, 0);
    const scrollToIndex = scrollToKey === undefined ? -1 : rows.findIndex((row) => row.key === scrollToKey);

    const renderRow = ({ index, key, style }: ListRowProps) => {
      const row = rows[index];
      if (row.type === "table") {
        return (
          <div key={key} style={style} className="flex items-stretch">
            <button
              type="button"
              aria-expanded={!row.isCollapsed}
              onClick={() => {
                setScrollToKey(undefined);
                onToggleTable(row.table);
              }}
              className="flex w-full items-center gap-2 px-2 text-left text-sm font-semibold text-gray-100 hover:bg-gray-700/60"
            >
              <FontAwesomeIcon icon={row.isCollapsed ? faChevronRight : faChevronDown} className="w-2.5 shrink-0" />
              <span className="truncate">{row.table}</span>
              <span className="ml-auto shrink-0 tabular-nums text-gray-400">{row.total}</span>
            </button>
          </div>
        );
      }

      const { match } = row;
      const isOpened = row.key === openedKey;
      return (
        <div key={key} style={style} className="flex items-stretch">
          <button
            type="button"
            aria-current={isOpened || undefined}
            onClick={() => onOpenMatch(row.key, match)}
            title={`${match.packPath}\n${match.filePath}\n${match.columnName}\n${match.rowKey}`}
            className={
              "grid w-full grid-cols-[minmax(0,3fr)_minmax(0,2fr)_minmax(0,2fr)_minmax(0,2fr)] items-center gap-3 pl-7 pr-2 text-left text-sm " +
              (isOpened ? "bg-blue-900/50 hover:bg-blue-900/70" : "hover:bg-gray-700/60")
            }
          >
            <span className="truncate font-mono text-gray-50">
              {match.rowKey || `${localized.globalSearchRow || "row"} ${match.rowIndex + 1}`}
            </span>
            <span className="truncate text-gray-300">{match.columnName}</span>
            <span className="truncate text-gray-300">{match.packLabel}</span>
            <span className="truncate text-gray-400">{shortFileName(match.filePath)}</span>
          </button>
        </div>
      );
    };

    return (
      <section
        aria-label={localized.viewerReferencesTitle || "References"}
        className="flex h-full flex-col"
        data-testid="find-references-panel"
      >
        <div className="flex shrink-0 items-center gap-3 border-b border-gray-700 px-2 py-1 text-sm">
          <span className="shrink-0 text-gray-400">{localized.viewerReferencesTitle || "References"}</span>
          <span className="truncate font-mono text-gray-50" title={search.query.value}>
            {search.query.value}
          </span>
          <span className="truncate text-gray-400">
            {search.query.table} · {search.query.column}
          </span>
          <span role="status" className="ml-auto flex shrink-0 items-center gap-3 tabular-nums text-gray-300">
            {search.status === "loading" && (localized.globalSearchRunning || "Searching…")}
            {result &&
              (localized.viewerReferencesCount || "References: {{count}}").replace("{{count}}", String(result.total))}
            {result && result.total > listedCount && (
              <span className="text-amber-400">
                {(localized.viewerReferencesTruncated || "Only the first {{count}} are listed").replace(
                  "{{count}}",
                  String(listedCount),
                )}
              </span>
            )}
          </span>
          <button
            type="button"
            onClick={onClose}
            aria-label={localized.viewerCloseReferences || "Close references"}
            className="shrink-0 px-1 text-gray-400 hover:text-white"
          >
            <FontAwesomeIcon icon={faXmark} />
          </button>
        </div>

        {!!result?.incompleteFiles && (
          <div className="shrink-0 px-2 py-1 text-xs text-amber-400">
            {(
              localized.viewerReferencesIncomplete ||
              "Table files that could not be read completely: {{count}}. References in them may be missing."
            ).replace("{{count}}", String(result.incompleteFiles))}
          </div>
        )}

        <div className="min-h-0 flex-1">
          {search.status === "loading" && (
            <div className="flex items-center gap-2 p-3 text-sm text-gray-400">
              <div
                aria-hidden="true"
                className="h-3 w-3 shrink-0 animate-spin rounded-full border-2 border-gray-600 border-t-blue-400"
              />
              {localized.globalSearchRunning || "Searching…"}
            </div>
          )}
          {search.status === "error" && (
            <div role="alert" className="p-3 text-sm text-red-300">
              {localized.viewerReferencesFailed || "The references could not be searched."}
              {search.message && <div className="wrap-break-word text-gray-300">{search.message}</div>}
            </div>
          )}
          {result && rows.length === 0 && (
            <div className="p-3 text-sm text-gray-400">{localized.viewerNoReferences || "No references found."}</div>
          )}
          {rows.length > 0 && (
            <AutoSizer>
              {({ height, width }) => (
                <List
                  width={width}
                  height={height}
                  rowCount={rows.length}
                  rowHeight={({ index }) => (rows[index].type === "table" ? TABLE_ROW_HEIGHT : MATCH_ROW_HEIGHT)}
                  rowRenderer={renderRow}
                  overscanRowCount={12}
                  scrollToAlignment="center"
                  scrollToIndex={scrollToIndex}
                />
              )}
            </AutoSizer>
          )}
        </div>
      </section>
    );
  },
);

export default FindReferencesPanel;
