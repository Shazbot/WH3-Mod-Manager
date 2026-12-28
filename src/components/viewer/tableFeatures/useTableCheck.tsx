import { useCallback, useMemo, useRef, useState } from "react";

import type { TableProblem, TableProblemKind } from "@/src/dbTableTools/check";
import type { PackedFile } from "@/src/packFileTypes";
import { getPackNameFromPath } from "@/src/utility/packFileHelpers";
import { runGuarded } from "@/src/utility/runGuarded";
import TableCheckPanel, { type TableCheckStatus } from "./TableCheckPanel";
import { getProblemMessage, getShortTablePath } from "./tableCheckText";
import type { TableFeature, TableFeatureContext } from "./types";

const FEATURE_ID = "check";

type CheckRun = { packPath: string; filePath?: string; status: TableCheckStatus };

/** What happened to the open tables since the check was started. */
type EditLog = {
  tableKey: string;
  packFile: PackedFile;
  rowCount: number;
  hasEdits: boolean;
  /** Tables whose rows were inserted or removed: the problems' row numbers no longer fit them. */
  movedTables: string[];
};

const getTableKey = (packPath: string, filePath: string) =>
  `${packPath}|${filePath}`.replaceAll("/", "\\").toLowerCase();

const isDbFile = (filePath: string) => /^db[\\/]/i.test(filePath);

const followEdits = (log: EditLog, context: TableFeatureContext): EditLog => {
  const tableKey = getTableKey(context.packPath, context.packedFilePath);
  const rowCount = context.prepared.data.length;
  const isEdit = tableKey === log.tableKey;
  const hasMovedRows = isEdit && rowCount !== log.rowCount && !log.movedTables.includes(tableKey);
  return {
    tableKey,
    packFile: context.packFile,
    rowCount,
    hasEdits: log.hasEdits || isEdit,
    movedTables: hasMovedRows ? [...log.movedTables, tableKey] : log.movedTables,
  };
};

/** Lists broken references, duplicate keys and other problems. */
export const useTableCheck = (context: TableFeatureContext | undefined): TableFeature => {
  // The run outlives the table it was started from, so opening a result does not lose the list.
  const [run, setRun] = useState<CheckRun>();
  const [editLog, setEditLog] = useState<EditLog>();
  const [kindFilter, setKindFilter] = useState<TableProblemKind>();
  const [openedProblem, setOpenedProblem] = useState<TableProblem>();
  const lastRunIdRef = useRef(0);

  // Adjusted while rendering, so no render shows old problems on rows that have moved.
  if (editLog && context && editLog.packFile !== context.packFile) setEditLog(followEdits(editLog, context));

  const startCheck = useCallback(
    async (packPath: string, filePath: string | undefined) => {
      if (!context) return;
      const runId = lastRunIdRef.current + 1;
      lastRunIdRef.current = runId;
      const finish = (status: TableCheckStatus) => {
        if (lastRunIdRef.current === runId) setRun({ packPath, filePath, status });
      };
      setRun({ packPath, filePath, status: { state: "running" } });
      setEditLog({
        tableKey: getTableKey(context.packPath, context.packedFilePath),
        packFile: context.packFile,
        rowCount: context.prepared.data.length,
        hasEdits: false,
        movedTables: [],
      });
      setKindFilter(undefined);
      setOpenedProblem(undefined);
      context.setActivePanelId(FEATURE_ID);
      await runGuarded(
        async () => {
          const result = await window.api?.runDbTableTool("checkTables", packPath, filePath ? { filePath } : {});
          if (!result) throw new Error("No answer");
          finish({ state: "done", result });
        },
        {
          onError: (error) =>
            finish({ state: "error", message: error instanceof Error ? error.message : String(error) }),
        },
      );
    },
    [context],
  );

  const isPanelOpen = context?.activePanelId === FEATURE_ID;
  const hasRun = run !== undefined;

  const toolbar = useMemo(() => {
    if (!context) return undefined;
    const { localized, packPath, packedFilePath, setActivePanelId } = context;
    const buttonClass =
      "px-2 py-1 text-sm border bg-gray-700 border-gray-600 text-gray-200 hover:bg-gray-600 " +
      "disabled:opacity-50 disabled:cursor-not-allowed disabled:hover:bg-gray-700";
    return (
      <div className="flex">
        <button
          type="button"
          disabled={!isDbFile(packedFilePath)}
          onClick={() => void startCheck(packPath, packedFilePath)}
          title={
            localized.viewerCheckTableTitle ||
            "Look for broken references, duplicate or empty keys and missing texts in this table"
          }
          className={`${buttonClass} rounded-l`}
        >
          {localized.viewerCheckTable || "Check table"}
        </button>
        <button
          type="button"
          onClick={() => void startCheck(packPath, undefined)}
          title={localized.viewerCheckPackTitle || "Check every table of this pack"}
          className={`${buttonClass} -ml-px ${hasRun && !isPanelOpen ? "" : "rounded-r"}`}
        >
          {localized.viewerCheckPack || "Check whole pack"}
        </button>
        {hasRun && !isPanelOpen && (
          <button
            type="button"
            onClick={() => setActivePanelId(FEATURE_ID)}
            className={`${buttonClass} -ml-px rounded-r`}
          >
            {localized.viewerCheckShowResults || "Show results"}
          </button>
        )}
      </div>
    );
  }, [context, hasRun, isPanelOpen, startCheck]);

  const panel = useMemo(() => {
    if (!context || !run || !isPanelOpen) return undefined;
    const { localized, openTableRow, setActivePanelId } = context;
    const packName = getPackNameFromPath(run.packPath) ?? run.packPath;
    return (
      <TableCheckPanel
        localized={localized}
        status={run.status}
        scopeLabel={run.filePath ? `${packName}: ${getShortTablePath(run.filePath)}` : packName}
        isStale={editLog?.hasEdits ?? false}
        kindFilter={kindFilter}
        onKindFilterChange={setKindFilter}
        openedProblem={openedProblem}
        onOpenProblem={(problem) => {
          setOpenedProblem(problem);
          openTableRow({
            packPath: run.packPath,
            filePath: problem.filePath,
            rowIndex: problem.rowIndex ?? 0,
            columnName: problem.columnName,
          });
        }}
        onCheckAgain={() => void startCheck(run.packPath, run.filePath)}
        onClose={() => {
          lastRunIdRef.current += 1;
          setRun(undefined);
          setEditLog(undefined);
          setActivePanelId(undefined);
        }}
      />
    );
  }, [context, editLog, isPanelOpen, kindFilter, openedProblem, run, startCheck]);

  /** The problems of the open table by row and column. */
  const cellProblems = useMemo(() => {
    if (!context || !isPanelOpen || run?.status.state !== "done") return undefined;
    const tableKey = getTableKey(context.packPath, context.packedFilePath);
    if (editLog?.movedTables.includes(tableKey)) return undefined;
    const cells = new Map<number, Map<number, TableProblem[]>>();
    for (const problem of run.status.result.problems) {
      if (problem.rowIndex === undefined || getTableKey(run.packPath, problem.filePath) !== tableKey) continue;
      const col = context.schema.fields.findLastIndex((field) => field.name === problem.columnName);
      // A cell that was changed since is no longer the one the problem is about.
      if (context.prepared.chunkedTable[problem.rowIndex]?.[col]?.resolvedKeyValue !== problem.value) continue;
      const row = cells.get(problem.rowIndex) ?? new Map<number, TableProblem[]>();
      row.set(col, [...(row.get(col) ?? []), problem]);
      cells.set(problem.rowIndex, row);
    }
    return cells.size > 0 ? cells : undefined;
  }, [context, editLog, isPanelOpen, run]);

  const localized = context?.localized;
  return useMemo<TableFeature>(() => {
    if (!cellProblems || !localized) return { id: FEATURE_ID, toolbar, panel };
    return {
      id: FEATURE_ID,
      toolbar,
      panel,
      getCellClass: (row, col) => {
        const problems = cellProblems.get(row)?.get(col);
        if (!problems) return undefined;
        return problems.some((problem) => problem.severity === "error")
          ? "pack-table-cell-problem-error"
          : "pack-table-cell-problem-warning";
      },
      getCellTooltip: (row, col) =>
        cellProblems
          .get(row)
          ?.get(col)
          ?.map((problem) => getProblemMessage(problem, localized))
          .join("\n"),
    };
  }, [cellProblems, localized, panel, toolbar]);
};
