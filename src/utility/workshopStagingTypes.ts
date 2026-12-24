// Types only: the Workshop staging types the renderer reads.

export type WorkshopModStagingMode = "disabled" | "copy" | "symlink";
export type WorkshopStagingProgressPhase =
  | "planning"
  | "pruning"
  | "copying"
  | "optimizing"
  | "compressing"
  | "checkpointing"
  | "completed"
  | "canceled";
export interface WorkshopStagingProgress {
  phase: WorkshopStagingProgressPhase;
  current: number;
  total: number;
  modName?: string;
  fileIndex?: number;
  fileCount?: number;
  bytesCopied?: number;
  totalBytes?: number;
  message?: string;
  fraction?: number;
  modsDone?: number;
  modsTotal?: number;
  fromCache?: boolean;
}
export interface WorkshopStagingOptimizerSummary {
  sourceBytes: number;
  outputBytes: number;
  textureBytesSaved: number;
  drawCallsEliminated: number;
  mergedModelsGenerated: number;
}
