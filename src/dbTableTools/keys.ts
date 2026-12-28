import type { PackOrigin } from "./types";

export interface ReferenceKeysArgs {
  /** The referenced table and column. */
  table: string;
  column: string;
}

export interface ReferenceKeysResult {
  /** The distinct keys, sorted without regard to case. */
  keys: string[];
  /** The localised name of each key, "" without one. Empty when no key has a name. */
  names: string[];
  /** The packs, other than vanilla ones, that keys come from. */
  packs: Array<{ label: string; origin: PackOrigin }>;
  /** Index in `keys` -> index in `packs`. A key that is not listed comes from vanilla. */
  sources: Record<string, number>;
  /** Whether a key that is not listed is known not to exist: the vanilla table and every mod's files were read. */
  complete: boolean;
}
