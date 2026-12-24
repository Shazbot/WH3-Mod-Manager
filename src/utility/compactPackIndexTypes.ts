// Types only.
import type { PackHeader, PackSource } from "../packFileTypes";
import type { FrontCodedBlock } from "../vanillaDbCache/frontCodedBlock";

/**
 * A pack directory without one JS object and one filename string per embedded file.
 * Parallel arrays use the filename's front-coded rank as their key.
 */
export interface CompactPackIndex extends PackSource {
  size: number;
  mtimeMs: number;
  packHeader: PackHeader;
  dependencyPacks: string[];
  names: FrontCodedBlock;
  fileSizes: Uint32Array;
  startPositions: Float64Array;
  compressionFlags: Uint8Array;
}
