/**
 * S21 legacy-oracle adapter. Its implementation always selects the historical Node fallbacks;
 * it intentionally contains no calls or types for the live S6 backend commands.
 */
export type WorkshopStagingCommands = never;

export interface WorkshopStagingMetadata {
  exists: boolean;
  isFile: boolean;
  isDirectory: boolean;
  isLink: boolean;
  size?: number;
  mtimeMs?: number;
  blocks?: number;
  linkTargetUnits?: number[];
}

export interface WorkshopStagingFolderInfo {
  size: number;
  hasContents: boolean;
}

export interface WorkshopStagingPlaceResult {
  method: "hard link" | "copy";
  reason?: string;
}

export interface WorkshopStagingManifestRead {
  contents: string | null;
  errorCode?: string;
  errorMessage?: string;
}

export const workshopStagingNative = {
  commands: (): WorkshopStagingCommands | undefined => undefined,
  cancel: (_requestId: string): void => undefined,
};

export const freeBytesNative = {
  commands: () => undefined,
};

export const getNativeFreeBytes = async (_path: string): Promise<number | undefined> => undefined;
export const getWorkshopStagingReclaimableSize = async (_path: string): Promise<number | undefined> => undefined;
export const inspectWorkshopStagingPath = async (
  _path: string,
  _followLinks: boolean,
): Promise<WorkshopStagingMetadata | undefined> => undefined;
export const listWorkshopStagingEntries = async (
  _path: string,
  _filesOnly: boolean,
): Promise<string[] | undefined> => undefined;
export const readWorkshopStagingText = async (_path: string): Promise<WorkshopStagingManifestRead | undefined> => undefined;
export const writeWorkshopStagingText = async (_path: string, _contents: string): Promise<boolean | undefined> => undefined;
export const copyWorkshopStagingFile = async (
  _sourcePath: string,
  _destinationPath: string,
  _sourceSize: number,
  _sourceMtimeMs: number,
  _signal?: AbortSignal,
  _onBytesCopied?: (bytesCopied: number) => void,
): Promise<{ bytesCopied?: number } | undefined> => undefined;
export const placeWorkshopStagingCachedPack = async (
  _sourcePath: string,
  _destinationPath: string,
  _sourceSize: number,
  _sourceMtimeMs: number,
  _signal?: AbortSignal,
  _onBytesCopied?: (bytesCopied: number) => void,
): Promise<WorkshopStagingPlaceResult | undefined> => undefined;
export const createWorkshopStagingDirectory = async (_path: string): Promise<boolean | undefined> => undefined;
export const createWorkshopStagingSymlink = async (
  _sourcePath: string,
  _destinationPath: string,
  _signal?: AbortSignal,
): Promise<boolean | undefined> => undefined;
export const removeWorkshopStagingEntry = async (_path: string): Promise<boolean | undefined> => undefined;
export const cleanupWorkshopStagingRoot = async (_path: string): Promise<boolean | undefined> => undefined;
export const getWorkshopStagingFolderInfo = async (_path: string): Promise<WorkshopStagingFolderInfo | undefined> => undefined;
