/** Maximum tries to write the launch option pack while the previous game still holds it. */
export const OPTION_PACK_MAX_ATTEMPTS = 10;
export const OPTION_PACK_RETRY_DELAY_MS = 500;

/** Windows reports a file the game still holds open without sharing as EBUSY, EPERM or EACCES. */
const LOCK_ERROR_CODES = new Set(["EBUSY", "EPERM", "EACCES"]);
const errorCode = (error: unknown): string | undefined =>
  typeof error === "object" && error !== null && "code" in error
    ? String((error as { code: unknown }).code)
    : undefined;
export const isFileLockError = (error: unknown): boolean => LOCK_ERROR_CODES.has(errorCode(error) ?? "");
export const isFileMissingError = (error: unknown): boolean => errorCode(error) === "ENOENT";

export type OptionPackOutcome =
  /** The pack was written and belongs in the mod list. */
  | "written"
  /** No option produced a file: the old pack stays untouched and must not be loaded. */
  | "nothing-to-write"
  /** Still locked after every retry: the game was terminated, launch goes on without the pack. */
  | "lock-timeout"
  /** A non-lock failure: reported, launch goes on without the pack, the game is not touched. */
  | "error";

export type OptionPackDeps = {
  /** Throws when the existing pack cannot be opened. */
  checkLock: () => Promise<void>;
  /** Writes the pack; resolves false when there was nothing to write. */
  write: () => Promise<boolean>;
  terminateGame: () => void;
  /** Toast shown on the first lock retry. */
  notifyRetry: (message: string) => void;
  reportError: (message: string, error: unknown) => void;
  delay?: (ms: number) => Promise<void>;
};

const sleep = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/**
 * Writes the launch option pack. A missing old file is normal; only a lock error is retried, and only exhausted lock
 * retries terminate the game. Any other failure is reported and never terminates anything.
 */
export const writeLaunchOptionPack = async (deps: OptionPackDeps): Promise<OptionPackOutcome> => {
  const delay = deps.delay ?? sleep;
  for (let attempt = 0; attempt < OPTION_PACK_MAX_ATTEMPTS; attempt++) {
    try {
      try {
        await deps.checkLock();
      } catch (error) {
        if (!isFileMissingError(error)) throw error;
      }
      return (await deps.write()) ? "written" : "nothing-to-write";
    } catch (error) {
      if (!isFileLockError(error)) {
        deps.reportError(
          `Could not write the launch option pack, starting without it: ${error instanceof Error ? error.message : String(error)}`,
          error,
        );
        return "error";
      }
      await delay(OPTION_PACK_RETRY_DELAY_MS);
      if (attempt === 0) deps.notifyRetry("Game still closing, retrying...");
      if (attempt === OPTION_PACK_MAX_ATTEMPTS - 1) deps.terminateGame();
    }
  }
  return "lock-timeout";
};
