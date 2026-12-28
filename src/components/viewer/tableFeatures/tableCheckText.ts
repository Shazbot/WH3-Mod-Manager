import type { TableProblem, TableProblemKind } from "@/src/dbTableTools/check";

/** Fills `{{name}}` placeholders. Values are inserted as they are: keys may hold `$`. */
export const fillPlaceholders = (template: string, values: Record<string, string | number>): string =>
  template.replace(/\{\{(\w+)\}\}/g, (placeholder, name: string) => String(values[name] ?? placeholder));

/** `db\units_tables\my_mod` -> `units_tables\my_mod` */
export const getShortTablePath = (filePath: string): string => filePath.replace(/^db[\\/]/i, "");

export const getProblemKindLabel = (kind: TableProblemKind, localized: Record<string, string>): string => {
  switch (kind) {
    case "brokenReference":
      return localized.viewerCheckBrokenReference || "Broken reference";
    case "duplicateKey":
      return localized.viewerCheckDuplicateKey || "Duplicate key";
    case "emptyKey":
      return localized.viewerCheckEmptyKey || "Empty key";
    case "missingLocalisation":
      return localized.viewerCheckMissingText || "Missing text";
    case "unreadableTable":
      return localized.viewerCheckUnreadableTable || "Unreadable table";
  }
};

export const getProblemMessage = (problem: TableProblem, localized: Record<string, string>): string => {
  switch (problem.kind) {
    case "brokenReference": {
      const [table, column] = problem.reference ?? ["", ""];
      const template =
        problem.severity === "error"
          ? localized.viewerCheckBrokenReferenceMessage ||
            "“{{value}}” does not exist in {{table}} (column {{column}}) in this pack, the other open packs, the enabled mods or vanilla"
          : localized.viewerCheckLooseReferenceMessage ||
            "“{{value}}” does not exist in {{table}} (column {{column}}). Vanilla has such values in this column too, so it may be fine";
      return fillPlaceholders(template, { value: problem.value, table, column });
    }
    case "duplicateKey": {
      const other = problem.otherRow;
      const row = (other?.rowIndex ?? 0) + 1;
      if (!other || other.filePath === problem.filePath) {
        return fillPlaceholders(localized.viewerCheckDuplicateKeyMessage || "Same key as row {{row}}", { row });
      }
      return fillPlaceholders(
        localized.viewerCheckDuplicateKeyFileMessage ||
          "Same key as row {{row}} of {{file}}. The game uses only one of the two",
        { row, file: getShortTablePath(other.filePath) },
      );
    }
    case "emptyKey":
      return localized.viewerCheckEmptyKeyMessage || "The key is empty";
    case "missingLocalisation":
      return fillPlaceholders(localized.viewerCheckMissingTextMessage || "No text for {{key}}", {
        key: problem.locKey ?? "",
      });
    case "unreadableTable":
      return fillPlaceholders(
        localized.viewerCheckUnreadableTableMessage || "Not all of the table could be read or checked. {{error}}",
        { error: problem.detail ?? "" },
      ).trim();
  }
};
