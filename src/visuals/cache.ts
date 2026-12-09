import { clearFeatureModSegmentsMemory } from "../featureModSegmentsCache";

/**
 * Bump whenever the cached shape changes. Since S17 only the headless catalog (`referenceCache.ts`) reads these legacy
 * files, read-only; the app's Visuals file lists live in the Rust session's own cache (`files-cache-<game>.bin`).
 */
export const VISUALS_DATA_CACHE_VERSION = 7;
/** Subfolder under `app.getPath("userData")`, so the two files stay together. */
export const VISUALS_CACHE_DIR = "visuals";

export type VisualsFileExtension = "variantmeshdefinition" | "wsmodel" | "rigid_model_v2" | "xml.material" | "dds";

export interface VisualsFileResult {
  path: string;
  ext: VisualsFileExtension;
}

export type VisualsVariantDetails = {
  techFolder: string;
  variantFilename: string;
  lowPolyFilename: string;
  mountScale: string;
  scale: string;
  scaleVariation: string;
  superLowPolyFilename: string;
};

export interface VisualsTableContribution {
  variants: Array<[variantName: string, variantFilename: string]>;
  variantDetails?: Array<[variantName: string, details: VisualsVariantDetails]>;
  unitVariants: Array<[unitKey: string, faction: string, variantName: string, name?: string, unitCard?: string]>;
  landUnits: string[];
  /** Land-unit caste metadata from main_units, kept optional for callers constructing old fixtures. */
  mainUnits?: Array<[landUnitKey: string, caste: string]>;
  /** Main-unit -> land-unit links used to join Unit Viewer permissions to Visuals rows. */
  mainUnitLinks?: Array<[unitKey: string, landUnitKey: string]>;
  /** Main-unit -> faction permissions used by Unit Viewer to build culture/subculture groups. */
  unitPermissions?: Array<[unitKey: string, factionKey: string]>;
  /** Faction -> subculture metadata used to resolve a variant's culture. */
  factions?: Array<[factionKey: string, subculture: string]>;
  /** Subculture -> culture metadata used to group the Visuals list. */
  culturesSubcultures?: Array<[subculture: string, culture: string]>;
}

export interface VisualsPackCacheIdentity {
  packPath: string;
  size: number;
  mtimeMs: number;
}

export interface VisualsPackCacheEntry {
  identity: VisualsPackCacheIdentity;
  /**
   * Legacy (S3a): the unit list's tables and locs are built and cached by the Rust `visuals_units` command now, so the
   * app no longer writes `tables` or `locs`. Entries written by older versions still carry them; the headless catalog
   * (`referenceCache.ts`) reads them read-only and falls back to the pack sources when they are missing.
   */
  tables?: {
    schemaHash: string;
    contribution: VisualsTableContribution;
  };
  /** Legacy, see `tables`. */
  locs?: Array<[key: string, value: string]>;
  /** Only searchable paths and extensions, never model or XML payloads. */
  files?: VisualsFileResult[];
}

export const getVisualsFileExtension = (fileName: string): VisualsFileExtension | undefined => {
  const normalizedName = fileName.toLowerCase();
  if (normalizedName.endsWith(".xml.material")) return "xml.material";
  if (normalizedName.endsWith(".variantmeshdefinition")) return "variantmeshdefinition";
  if (normalizedName.endsWith(".wsmodel")) return "wsmodel";
  if (normalizedName.endsWith(".rigid_model_v2")) return "rigid_model_v2";
  if (normalizedName.endsWith(".dds")) return "dds";
  return undefined;
};

export const clearVisualsMemoryCache = () => {
  clearFeatureModSegmentsMemory(VISUALS_CACHE_DIR);
};
