/**
 * The row issues of the Ancillaries tab: the shape the backend's `ancillaries_detail` reports them in (`rowIssues`,
 * checked against the base data, see `whmm-features/src/ancillaries/pending.rs`) and how the grid reads them.
 */

export type AncillariesRowIssueKind =
  | "missingKey"
  | "duplicateKey"
  | "overridesExisting"
  | "danglingReference"
  | "missingInfoRow";

export interface AncillariesRowIssue {
  /** The `AncillariesNewRow.id` the issue belongs to. */
  rowId: string;
  table: string;
  column: string;
  kind: AncillariesRowIssueKind;
  message: string;
}

/** The issues grouped by row, which is how the grid reads them. */
export const groupIssuesByRow = (issues: AncillariesRowIssue[]): Record<string, AncillariesRowIssue[]> => {
  const byRow: Record<string, AncillariesRowIssue[]> = {};
  for (const issue of issues) (byRow[issue.rowId] ||= []).push(issue);
  return byRow;
};
