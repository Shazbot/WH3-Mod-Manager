// Renderer-safe: types only. The planning itself is the Rust `pack_import_plan` command.

export type PackImportSourceKind = "file" | "folder";

export interface PackImportSource {
  path: string;
  kind: PackImportSourceKind;
}

export interface PackImportItem {
  diskPath: string;
  packFilePath: string;
  isRpfmTsv: boolean;
  conflictsWith?: "pack" | "unsaved";
}

export interface PackImportPlanError {
  diskPath: string;
  message: string;
}

export interface PackImportPlan {
  items: PackImportItem[];
  errors: PackImportPlanError[];
}

/** The two places a destination can already be taken, kept apart so the modal can say which. */
export interface ExistingPackFilePaths {
  pack: string[];
  unsaved: string[];
}
