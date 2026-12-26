export interface OnnxJoinStep {
  tableName: string;
  column: string;
  targetTable: string;
  targetColumn: string;
}

export type OnnxInputBinding =
  | { kind: "column"; tableName: string; column: string; path: OnnxJoinStep[]; missingAsNaN?: boolean }
  | { kind: "column-present"; tableName: string; column: string; path: OnnxJoinStep[] }
  | { kind: "constant"; value: string | number }
  | { kind: "reference-present"; tableName: string; path: OnnxJoinStep[] }
  | { kind: "unresolved"; reason?: string };

export type OnnxOutputMode = "delta" | "add" | "replace";

export interface OnnxOutputBinding {
  enabled: boolean;
  tableName: string;
  column: string;
  path: OnnxJoinStep[];
  mode: OnnxOutputMode;
  /** Optional per-output delta multiplier, overridden by the linked flow option when present. */
  strength?: number;
  strengthOptionId?: string;
  roundPrediction?: boolean;
}
