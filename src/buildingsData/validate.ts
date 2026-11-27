/**
 * The issues the backend reports for the pending rows (`rowIssues` of `getBuildingsRegionView`): a reference to a key
 * nothing defines, or a key that overrides a row the game already ships. The checks themselves run in the backend
 * (`whmm-features` `buildings::pending::validate_rows`); this module keeps the types and the grid's grouping.
 */

export type BuildingsRowIssueKind = "missingKey" | "duplicateKey" | "overridesExisting" | "danglingReference";

export interface BuildingsRowIssue {
  /** The `BuildingsNewRow.id` the issue belongs to. */
  rowId: string;
  table: string;
  column: string;
  kind: BuildingsRowIssueKind;
  message: string;
}

/** The issues grouped by row, which is how the grid reads them. */
export const groupIssuesByRow = (issues: BuildingsRowIssue[]): Record<string, BuildingsRowIssue[]> => {
  const byRow: Record<string, BuildingsRowIssue[]> = {};
  for (const issue of issues) (byRow[issue.rowId] ||= []).push(issue);
  return byRow;
};
