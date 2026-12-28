/**
 * The pack viewer's table tools: one backend command (`app_db_table_tool`) with one request per tool. Each tool's own
 * module holds its arguments and result, which mirror the structs in `native/crates/whmm-backend/src/db_tools/`.
 */
import type { CheckTablesArgs, CheckTablesResult } from "./check";
import type { CompareTableArgs, CompareTableResult } from "./compare";
import type { ReferenceKeysArgs, ReferenceKeysResult } from "./keys";
import type { RowNamesArgs, RowNamesResult } from "./names";
import type { FindReferencesArgs, FindReferencesResult } from "./references";

/** Why a pack takes part in a result. */
export type PackOrigin = "current" | "open" | "enabledMod" | "vanilla";

export interface DbTableTools {
  compareTable: { args: CompareTableArgs; result: CompareTableResult };
  findReferences: { args: FindReferencesArgs; result: FindReferencesResult };
  referenceKeys: { args: ReferenceKeysArgs; result: ReferenceKeysResult };
  rowNames: { args: RowNamesArgs; result: RowNamesResult };
  checkTables: { args: CheckTablesArgs; result: CheckTablesResult };
}

/** Rejects with the backend's message. The answer includes the viewer's unsaved edits of every open pack. */
export type RunDbTableTool = <T extends keyof DbTableTools>(
  tool: T,
  packPath: string,
  args: DbTableTools[T]["args"],
) => Promise<DbTableTools[T]["result"]>;
