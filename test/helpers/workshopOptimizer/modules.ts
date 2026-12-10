import * as prodCache from "../../../src/workshopModOptimizer/cache";
import * as prodCacheKey from "../../../src/workshopModOptimizer/cacheKey";
import * as prodHostRunner from "../../../src/workshopModOptimizer/hostRunner";
import * as prodOptimizer from "../../../src/workshopModOptimizer/optimizer";
import * as prodPackInspection from "../../../src/workshopModOptimizer/packInspection";
import * as prodVisualCheck from "../../../src/workshopModOptimizer/visualCheck";
import * as legacyCache from "../legacyOptimizer/cache";
import * as legacyCacheKey from "../legacyOptimizer/cacheKey";
import * as legacyHostRunner from "../legacyOptimizer/hostRunner";
import * as legacyOptimizer from "../legacyOptimizer/optimizer";
import * as legacyPackInspection from "../legacyOptimizer/packInspection";
import * as legacyVisualCheck from "../legacyOptimizer/visualCheck";

/** One implementation of the TS optimizer code: the production files, or the frozen legacy copies. */
export interface OptimizerModules {
  name: "production" | "legacy";
  cache: typeof prodCache;
  cacheKey: typeof prodCacheKey;
  hostRunner: typeof prodHostRunner;
  optimizer: typeof prodOptimizer;
  packInspection: typeof prodPackInspection;
  visualCheck: typeof prodVisualCheck;
}

// S20-2 removes `productionModules` together with the production files; the legacy copies stay.
export const productionModules: OptimizerModules = {
  name: "production",
  cache: prodCache,
  cacheKey: prodCacheKey,
  hostRunner: prodHostRunner,
  optimizer: prodOptimizer,
  packInspection: prodPackInspection,
  visualCheck: prodVisualCheck,
};

export const legacyModules: OptimizerModules = {
  name: "legacy",
  // The legacy classes have their own private members, so TypeScript sees them as different types.
  cache: legacyCache as unknown as typeof prodCache,
  cacheKey: legacyCacheKey,
  hostRunner: legacyHostRunner as unknown as typeof prodHostRunner,
  optimizer: legacyOptimizer as unknown as typeof prodOptimizer,
  packInspection: legacyPackInspection,
  visualCheck: legacyVisualCheck,
};
