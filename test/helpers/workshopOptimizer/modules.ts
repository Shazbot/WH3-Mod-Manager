import * as legacyCache from "../legacyOptimizer/cache";
import * as legacyCacheKey from "../legacyOptimizer/cacheKey";
import * as legacyHostRunner from "../legacyOptimizer/hostRunner";
import * as legacyOptimizer from "../legacyOptimizer/optimizer";
import * as legacyPackInspection from "../legacyOptimizer/packInspection";
import * as legacyVisualCheck from "../legacyOptimizer/visualCheck";

/** Frozen TypeScript oracle retained after the production optimizer moves to Rust. */
export interface OptimizerModules {
  name: "legacy";
  cache: typeof legacyCache;
  cacheKey: typeof legacyCacheKey;
  hostRunner: typeof legacyHostRunner;
  optimizer: typeof legacyOptimizer;
  packInspection: typeof legacyPackInspection;
  visualCheck: typeof legacyVisualCheck;
}

export const legacyModules: OptimizerModules = {
  name: "legacy",
  cache: legacyCache,
  cacheKey: legacyCacheKey,
  hostRunner: legacyHostRunner,
  optimizer: legacyOptimizer,
  packInspection: legacyPackInspection,
  visualCheck: legacyVisualCheck,
};

/** Existing fixture generators use this name for the frozen reference implementation. */
export const productionModules = legacyModules;
