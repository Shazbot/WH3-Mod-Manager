import React, { useMemo } from "react";
import { AutoSizer, List, type ListRowProps } from "react-virtualized";
import { FontAwesomeIcon } from "@fortawesome/react-fontawesome";
import { faCircleXmark, faTriangleExclamation, faXmark } from "@fortawesome/free-solid-svg-icons";

import type { CheckTablesResult, TableProblem, TableProblemKind, TableProblemSeverity } from "@/src/dbTableTools/check";
import { fillPlaceholders, getProblemKindLabel, getProblemMessage, getShortTablePath } from "./tableCheckText";

export type TableCheckStatus =
  | { state: "running" }
  | { state: "error"; message: string }
  | { state: "done"; result: CheckTablesResult };

export type TableCheckPanelProps = {
  localized: Record<string, string>;
  status: TableCheckStatus;
  /** What was checked: a table file or a pack. */
  scopeLabel: string;
  /** Something was edited after the check. */
  isStale: boolean;
  kindFilter: TableProblemKind | undefined;
  onKindFilterChange: (kind: TableProblemKind | undefined) => void;
  /** The problem opened last. Kept by the owner: the panel is unmounted while the next table loads. */
  openedProblem: TableProblem | undefined;
  onOpenProblem: (problem: TableProblem) => void;
  onCheckAgain: () => void;
  onClose: () => void;
};

const ROW_HEIGHT = 28;

const SeverityIcon = ({
  severity,
  localized,
}: {
  severity: TableProblemSeverity;
  localized: Record<string, string>;
}) => {
  const label =
    severity === "error" ? localized.viewerCheckError || "Error" : localized.viewerCheckWarning || "Warning";
  return (
    <span role="img" aria-label={label} title={label} className="w-4 shrink-0 text-center">
      <FontAwesomeIcon
        icon={severity === "error" ? faCircleXmark : faTriangleExclamation}
        className={severity === "error" ? "text-red-400" : "text-amber-400"}
      />
    </span>
  );
};

const TableCheckPanel = ({
  localized,
  status,
  scopeLabel,
  isStale,
  kindFilter,
  onKindFilterChange,
  openedProblem,
  onOpenProblem,
  onCheckAgain,
  onClose,
}: TableCheckPanelProps) => {
  const result = status.state === "done" ? status.result : undefined;
  const problems = useMemo(
    () => result?.problems.filter((problem) => !kindFilter || problem.kind === kindFilter) ?? [],
    [kindFilter, result],
  );
  const kinds = useMemo(() => [...new Set(result?.counts.map((count) => count.kind))], [result]);
  const shownCounts = result?.counts.filter((count) => !kindFilter || count.kind === kindFilter) ?? [];
  const total = shownCounts.reduce((sum, count) => sum + count.count, 0);
  const openedIndex = openedProblem ? problems.indexOf(openedProblem) : -1;

  const renderCounts = (kind: TableProblemKind | undefined) =>
    (["error", "warning"] as const).map((severity) => {
      const count =
        result?.counts
          .filter((entry) => entry.severity === severity && (!kind || entry.kind === kind))
          .reduce((sum, entry) => sum + entry.count, 0) ?? 0;
      if (count === 0) return null;
      return (
        <span key={severity} className="flex shrink-0 items-center gap-1 tabular-nums">
          <SeverityIcon severity={severity} localized={localized} />
          {count}
        </span>
      );
    });

  const renderRow = ({ index, key, style }: ListRowProps) => {
    const problem = problems[index];
    const message = getProblemMessage(problem, localized);
    const row =
      problem.rowIndex === undefined
        ? undefined
        : fillPlaceholders(localized.viewerCheckRow || "row {{row}}", { row: problem.rowIndex + 1 });
    return (
      <div key={key} style={style} className="flex items-center">
        <button
          type="button"
          onClick={() => onOpenProblem(problem)}
          aria-current={index === openedIndex || undefined}
          title={[problem.filePath, problem.rowKey, message].filter(Boolean).join("\n")}
          className={
            "flex h-full w-full items-center gap-3 px-2 text-left text-sm " +
            (index === openedIndex ? "bg-blue-700/40 hover:bg-blue-700/60" : "hover:bg-gray-700/60")
          }
        >
          <SeverityIcon severity={problem.severity} localized={localized} />
          <span className="w-1/4 shrink-0 truncate text-gray-200">{getShortTablePath(problem.filePath)}</span>
          <span className="w-1/5 shrink-0 truncate text-gray-400">
            {[row, problem.columnName].filter(Boolean).join(" · ")}
          </span>
          <span className="w-1/5 shrink-0 truncate font-mono text-gray-50">{problem.rowKey}</span>
          <span className="min-w-0 flex-1 truncate text-gray-200">{message}</span>
        </button>
      </div>
    );
  };

  const kindButtonClass = (isActive: boolean) =>
    "flex w-full items-center gap-2 rounded border px-2 py-1 text-left text-sm " +
    (isActive
      ? "border-blue-500 bg-blue-700 text-white hover:bg-blue-600"
      : "border-gray-600 bg-gray-700 text-gray-200 hover:bg-gray-600");

  return (
    <div className="flex h-full min-h-0 bg-gray-800" data-testid="table-check-panel">
      <div className="min-h-0 min-w-0 flex-1">
        {problems.length > 0 ? (
          <AutoSizer>
            {({ height, width }) => (
              <List
                width={width}
                height={height}
                rowCount={problems.length}
                rowHeight={ROW_HEIGHT}
                rowRenderer={renderRow}
                overscanRowCount={12}
                scrollToIndex={openedIndex}
              />
            )}
          </AutoSizer>
        ) : (
          <div role="status" className="flex items-center gap-2 p-3 text-sm text-gray-300">
            {status.state === "running" && (
              <>
                <span
                  aria-hidden="true"
                  className="h-3 w-3 shrink-0 animate-spin rounded-full border-2 border-gray-600 border-t-blue-400"
                />
                {localized.viewerCheckRunning || "Checking…"}
              </>
            )}
            {status.state === "error" && (
              <span className="text-red-300">
                {fillPlaceholders(localized.viewerCheckFailed || "The check failed: {{error}}", {
                  error: status.message,
                })}
              </span>
            )}
            {status.state === "done" && (localized.viewerCheckNoProblems || "No problems found.")}
          </div>
        )}
      </div>

      <div className="flex w-1/4 min-w-60 max-w-sm shrink-0 flex-col gap-2 overflow-y-auto border-l border-gray-700 p-2 scrollbar scrollbar-track-gray-700 scrollbar-thumb-blue-700">
        <div className="flex items-start gap-2">
          <div className="min-w-0 flex-1 text-sm font-medium text-gray-100">
            <div className="truncate" title={scopeLabel}>
              {scopeLabel}
            </div>
            {result && (
              <div className="text-xs font-normal text-gray-400">
                {fillPlaceholders(localized.viewerCheckScope || "Checked files: {{files}}, rows: {{rows}}", {
                  files: result.checkedFiles,
                  rows: result.checkedRows,
                })}
              </div>
            )}
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label={localized.viewerCheckClose || "Close the check results"}
            className="shrink-0 px-1 text-gray-400 hover:text-white"
          >
            <FontAwesomeIcon icon={faXmark} />
          </button>
        </div>

        {isStale && status.state !== "running" && (
          <div role="status" className="text-xs text-amber-400">
            {localized.viewerCheckStale || "The table was edited after this check, so the results may be out of date."}
          </div>
        )}
        {status.state !== "running" && (
          <button
            type="button"
            onClick={onCheckAgain}
            className="self-start rounded bg-blue-600 px-3 py-1.5 text-sm text-white hover:bg-blue-700"
          >
            {localized.viewerCheckAgain || "Check again"}
          </button>
        )}

        {result && kinds.length > 0 && (
          <div className="flex flex-col gap-1">
            <button
              type="button"
              aria-pressed={!kindFilter}
              onClick={() => onKindFilterChange(undefined)}
              className={kindButtonClass(!kindFilter)}
            >
              <span className="min-w-0 flex-1 truncate">{localized.viewerCheckAllProblems || "All problems"}</span>
              {renderCounts(undefined)}
            </button>
            {kinds.map((kind) => (
              <button
                key={kind}
                type="button"
                aria-pressed={kindFilter === kind}
                onClick={() => onKindFilterChange(kind)}
                className={kindButtonClass(kindFilter === kind)}
              >
                <span className="min-w-0 flex-1 truncate">{getProblemKindLabel(kind, localized)}</span>
                {renderCounts(kind)}
              </button>
            ))}
          </div>
        )}

        {result && (
          <div className="flex flex-col gap-1 text-xs text-gray-300">
            {total > problems.length && (
              <div>
                {fillPlaceholders(localized.viewerCheckListCut || "The list shows {{shown}} of {{total}} problems.", {
                  shown: problems.length,
                  total,
                })}
              </div>
            )}
            {result.uncheckedColumns.length > 0 && (
              <div title={result.uncheckedColumns.slice(0, 40).join("\n")}>
                {fillPlaceholders(
                  localized.viewerCheckUncheckedColumns ||
                    "Reference columns not checked, because the referenced table could not be read: {{count}}",
                  { count: result.uncheckedColumns.length },
                )}
              </div>
            )}
            {!result.localisationChecked && (
              <div>
                {localized.viewerCheckNoLocalisation ||
                  "Missing texts were not checked: the game's localisation could not be read."}
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
};

export default TableCheckPanel;
