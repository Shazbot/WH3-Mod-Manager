import { describe, expect, it } from "vitest";

import { groupIssuesByRow, type BuildingsRowIssue } from "../src/buildingsData/validate";

// The checks themselves moved to the backend (`validate_rows`, covered by the Rust unit tests and the parity goldens).
describe("groupIssuesByRow", () => {
  it("collects every issue a row has under its id", () => {
    const issues: BuildingsRowIssue[] = [
      { rowId: "r1", table: "building_levels_tables", column: "level_name", kind: "missingKey", message: "empty" },
      { rowId: "r1", table: "building_levels_tables", column: "chain", kind: "danglingReference", message: "none" },
      { rowId: "r2", table: "building_levels_tables", column: "chain", kind: "duplicateKey", message: "dup" },
    ];
    const grouped = groupIssuesByRow(issues);
    expect(Object.keys(grouped)).toEqual(["r1", "r2"]);
    expect(grouped.r1.map((issue) => issue.kind)).toEqual(["missingKey", "danglingReference"]);
  });

  it("is empty when there is nothing to report", () => {
    expect(groupIssuesByRow([])).toEqual({});
  });
});
