export type VisualCheckFailureCode =
  | "HOST_MISSING"
  | "HOST_TOO_OLD"
  | "INDEX_FAILED"
  | "HOST_FAILED"
  /** The host is a Windows program; on Linux it runs through Protontricks, which was not found. */
  | "PROTONTRICKS_REQUIRED";

export interface VisualCheckMod {
  name: string;
  path: string;
  workshopId?: string;
  reqModIdToName?: [string, string][];
  dependencyPacks?: string[];
}

export type VisualCheckEnabledMod = VisualCheckMod & { loadOrder?: number };

export interface VisualCheckFinding {
  severity: "error" | "warning" | "info";
  code: string;
  category: string;
  message: string;
  path: string;
  relatedPaths: string[];
  relatedCount: number;
  details?: string | null;
  usedByGame: boolean | null;
}

export interface VisualCheckReport {
  modName: string;
  modPath: string;
  generatedAt: number;
  elapsedSeconds: number;
  hostVersion?: string;
  summary: {
    errors: number;
    warnings: number;
    infos: number;
    byCode: Record<string, number>;
    byCategory: Record<string, number>;
    findingsUsed: number;
    findingsUnused: number;
    findingsUnknown: number;
    usageKnown: boolean;
    vmdsUsed: number;
    vmdsUnused: number;
  };
  findings: VisualCheckFinding[];
  reportPath: string;
  vmdCount: number;
  wsModelCount: number;
  rigidCount: number;
  materialCount: number;
}

export type VisualAssetCheckState =
  | { state: "idle" }
  | { state: "running"; modName: string; modPath: string; stage?: string; item?: string; fraction: number }
  | { state: "done"; report: VisualCheckReport }
  | {
      state: "failed";
      modName: string;
      modPath: string;
      code: VisualCheckFailureCode | "BUSY" | "NO_GAME";
      message: string;
    };
