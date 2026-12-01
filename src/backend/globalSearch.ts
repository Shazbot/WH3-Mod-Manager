// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// `runGlobalSearch` handler: building the `global_search` arguments, turning its events into the panel's
// `setGlobalSearchProgress` / `setGlobalSearchResults` payloads and its response into a `GlobalSearchResponse`.
// Kept free of Electron so they can be unit tested.
import type { GlobalSearchTarget } from "../globalSearch/plan";
import type {
  GlobalSearchProgress,
  GlobalSearchRequest,
  GlobalSearchResponse,
  GlobalSearchResult,
  GlobalSearchResultBatch,
} from "../globalSearch/types";
import type {
  GlobalSearchArgs,
  GlobalSearchProgressEvent,
  GlobalSearchResultsEvent,
  SearchResponse,
  VanillaPackIndexArg,
} from "./bindings";

export const GLOBAL_SEARCH_PROGRESS_EVENT = "global_search_progress";
export const GLOBAL_SEARCH_RESULTS_EVENT = "global_search_results";

/** Which vanilla sources a set of targets can read, so a pack-only search does not build any vanilla cache. */
export const vanillaSourcesNeeded = (targets: readonly GlobalSearchTarget[]) => {
  const vanilla = targets.filter((target) => target.kind === "vanilla");
  const wants = (...kinds: GlobalSearchTarget["kinds"]) =>
    vanilla.some((target) => target.kinds.some((kind) => kinds.includes(kind)));
  return { db: wants("db"), loc: wants("loc"), files: wants("text", "rigidModel") };
};

export interface GlobalSearchInputs {
  request: GlobalSearchRequest;
  /** `resolveSearchTargets` of the request. */
  targets: readonly GlobalSearchTarget[];
  game: string;
  schemaPath: string;
  /** Only the vanilla sources that exist and are current; an absent one is simply left out (Rust then warns). */
  vanillaDbCachePath?: string;
  vanillaLocCachePath?: string;
  /** Required: null when no index is wanted (or none can exist); identity + null path when it is not confirmed. */
  vanillaPackIndex: VanillaPackIndexArg | null;
  vanillaPackPathsInLoadOrder: readonly string[];
}

export const buildGlobalSearchArgs = (inputs: GlobalSearchInputs): GlobalSearchArgs => {
  const { request } = inputs;
  return {
    searchId: request.searchId,
    query: request.query,
    caseSensitive: request.caseSensitive,
    regex: request.regex,
    ...(request.locSearchIn ? { locSearchIn: request.locSearchIn } : {}),
    ...(request.maxResults !== undefined ? { maxResults: request.maxResults } : {}),
    ...(request.maxResultsPerTarget !== undefined ? { maxResultsPerTarget: request.maxResultsPerTarget } : {}),
    ...(request.maxResultsPerFile !== undefined ? { maxResultsPerFile: request.maxResultsPerFile } : {}),
    ...(request.maxFileBytes !== undefined ? { maxFileBytes: request.maxFileBytes } : {}),
    targets: inputs.targets.map((target) => ({
      kind: target.kind,
      ...(target.path !== undefined ? { path: target.path } : {}),
      label: target.label,
      kinds: [...target.kinds],
      ...(target.hasUnsavedChanges !== undefined ? { hasUnsavedChanges: target.hasUnsavedChanges } : {}),
    })),
    game: inputs.game,
    schemaPath: inputs.schemaPath,
    ...(inputs.vanillaDbCachePath ? { vanillaDbCachePath: inputs.vanillaDbCachePath } : {}),
    ...(inputs.vanillaLocCachePath ? { vanillaLocCachePath: inputs.vanillaLocCachePath } : {}),
    vanillaPackIndex: inputs.vanillaPackIndex,
    vanillaPackPathsInLoadOrder: [...inputs.vanillaPackPathsInLoadOrder],
  };
};

/**
 * A backend event listener for one `global_search` request. Events of other requests and other event names are
 * ignored. Progress goes to `onProgress` (the handler's own throttle sits behind it), result batches to `onResults`.
 */
export const createGlobalSearchEventListener = (
  requestId: string,
  handlers: {
    onProgress: (progress: GlobalSearchProgress) => void;
    onResults: (batch: GlobalSearchResultBatch) => void;
  },
) => {
  return (eventName: string, payloadJson: string) => {
    if (eventName !== GLOBAL_SEARCH_PROGRESS_EVENT && eventName !== GLOBAL_SEARCH_RESULTS_EVENT) return;
    let payload: GlobalSearchProgressEvent | GlobalSearchResultsEvent;
    try {
      payload = JSON.parse(payloadJson) as GlobalSearchProgressEvent | GlobalSearchResultsEvent;
    } catch {
      return;
    }
    if (payload.requestId !== requestId) return;
    if (eventName === GLOBAL_SEARCH_RESULTS_EVENT) {
      const { searchId, results } = payload as GlobalSearchResultsEvent;
      handlers.onResults({ searchId, results: results as unknown as GlobalSearchResult[] });
      return;
    }
    const event = payload as GlobalSearchProgressEvent;
    handlers.onProgress({
      searchId: event.searchId,
      stage: event.stage,
      targetsDone: event.targetsDone,
      targetsTotal: event.targetsTotal,
      filesScanned: event.filesScanned,
      ...(event.currentLabel != null ? { currentLabel: event.currentLabel } : {}),
      resultCount: event.resultCount,
      elapsedMs: event.elapsedMs ?? 0,
    });
  };
};

/** The wire response of the backend as the panel's `GlobalSearchResponse` (`elapsedMs` is `number | null` on the wire). */
export const toGlobalSearchResponse = (response: SearchResponse): GlobalSearchResponse => {
  const { elapsedMs, error, results, ...rest } = response;
  return {
    ...rest,
    results: results as unknown as GlobalSearchResult[],
    elapsedMs: elapsedMs ?? 0,
    ...(error != null ? { error } : {}),
  };
};

const emptyResponse = (searchId: string): GlobalSearchResponse => ({
  success: true,
  searchId,
  canceled: false,
  truncated: false,
  results: [],
  counts: { db: 0, loc: 0, text: 0, rigidModel: 0 },
  targetsSearched: 0,
  filesScanned: 0,
  skippedFiles: [],
  warnings: [],
  elapsedMs: 0,
});

/** A search stopped before the backend was called (the user cancelled while the vanilla caches were prepared). */
export const canceledGlobalSearchResponse = (searchId: string): GlobalSearchResponse => ({
  ...emptyResponse(searchId),
  canceled: true,
});

/** What the panel gets when the search itself fails: an error, including the addon being unavailable. */
export const failedGlobalSearchResponse = (
  searchId: string,
  canceled: boolean,
  error: string,
): GlobalSearchResponse => ({
  ...emptyResponse(searchId),
  success: false,
  canceled,
  error,
});
