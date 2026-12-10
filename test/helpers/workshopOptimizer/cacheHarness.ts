import { WorkshopOptimizerCache, type OptimizerCacheOptions } from "../../../src/workshopModOptimizer/cache";

/** The cache factory of the surviving cache tests; S20-2 swaps it for the backend command fake. */
export type TestOptimizerCache = WorkshopOptimizerCache;
export const makeTestCache = (options: OptimizerCacheOptions): TestOptimizerCache => new WorkshopOptimizerCache(options);
