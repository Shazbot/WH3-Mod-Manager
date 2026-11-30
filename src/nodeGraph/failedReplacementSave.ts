/**
 * A Save Changes result that failed AFTER it started writing a replacement pack. The write is in place
 * and merges into earlier saves of the same output, so the file may now be truncated under the original
 * pack's name. Main process only: keyed by the returned result object, which is not changed, because
 * results cross to the renderer. No Electron imports.
 */
export interface FailedReplacementSave {
  outputPath: string;
  replacedPackPaths: string[];
}

const failedReplacementSaves = new WeakMap<object, FailedReplacementSave>();

export const noteFailedReplacementSave = <T extends object>(result: T, save: FailedReplacementSave): T => {
  failedReplacementSaves.set(result, save);
  return result;
};

export const getFailedReplacementSave = (result: object | undefined | null): FailedReplacementSave | undefined =>
  result ? failedReplacementSaves.get(result) : undefined;
