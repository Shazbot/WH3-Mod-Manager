// No electron import: the native pre-filter is wired from ipcMainListeners but testable under node.
import { getNativeBinding, type NativeBinding } from "../native/loader";
import type { SearchMatcher } from "./matcher";
import { MAX_GLOBAL_SEARCH_QUERY_LENGTH, type GlobalSearchRequest } from "./types";

export interface PackPrefilterOptions {
  query: string;
  caseSensitive: boolean;
  text: boolean;
  rigid: boolean;
  /** Stored-size limit, compared like `forEachPackedFileBuffer` does. */
  maxFileBytes: number;
  /** Normalized (lower case, backslash) names the search is restricted to. */
  onlyNames?: readonly string[];
}

/** Names of wanted files that certainly hold no match, or `undefined` when nothing can be claimed. */
export type PackPrefilter = (packPath: string, options: PackPrefilterOptions) => Promise<Set<string> | undefined>;

/**
 * Only plain, non-empty literal queries are pre-filtered. U+FEFF (BOM handling) and U+FFFD (lossy
 * decoding) are left to the TypeScript scanners, as is anything the matcher itself rejects.
 */
export const canPrefilterQuery = (request: Pick<GlobalSearchRequest, "query" | "regex">, matcher: SearchMatcher) =>
  !request.regex &&
  !matcher.isEmpty &&
  matcher.isValidRegex &&
  request.query.length <= MAX_GLOBAL_SEARCH_QUERY_LENGTH &&
  !request.query.includes("\uFEFF") &&
  !request.query.includes("\uFFFD");

let warned = false;

export const createNativePackPrefilter = (options: {
  game: string;
  isCanceled: () => boolean;
  getBinding?: () => NativeBinding | undefined;
}): PackPrefilter => {
  return async (packPath, prefilterOptions) => {
    const binding = (options.getBinding ?? getNativeBinding)();
    if (!binding || options.isCanceled()) return undefined;
    const token = new binding.CancelToken();
    const poll = setInterval(() => {
      if (options.isCanceled()) token.cancel();
    }, 100);
    try {
      const { onlyNames, ...rest } = prefilterOptions;
      const result = await binding.prefilterSearchPack(
        packPath,
        { ...rest, game: options.game, ...(onlyNames ? { onlyNames: [...onlyNames] } : {}) },
        token,
      );
      return new Set(result.noMatch);
    } catch (error) {
      if (!options.isCanceled() && !warned) {
        warned = true;
        console.warn(`global search: native pre-filter unavailable (${error instanceof Error ? error.message : error})`);
      }
      return undefined;
    } finally {
      clearInterval(poll);
    }
  };
};
