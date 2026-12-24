import type { VanillaDbCacheBuildProgress } from "./progressTypes";

export type * from "./progressTypes";

export type VanillaDbCacheBuildProgressReporter = (progress: VanillaDbCacheBuildProgress) => void;

let reporter: VanillaDbCacheBuildProgressReporter | undefined;

/** Main-process integration installs this once IPC windows are available. */
export const setVanillaDbCacheBuildProgressReporter = (
  nextReporter: VanillaDbCacheBuildProgressReporter | undefined,
): void => {
  reporter = nextReporter;
};

export const reportVanillaDbCacheBuildProgress = (progress: VanillaDbCacheBuildProgress): void => {
  reporter?.(progress);
};
