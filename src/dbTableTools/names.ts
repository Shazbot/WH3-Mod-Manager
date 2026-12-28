export interface RowNamesArgs {
  table: string;
  filePath: string;
}

export interface RowNamesResult {
  /** The first non-empty localised text of each row that has one, by row index. In-game markup is still in it. */
  names: Record<string, string>;
  /** False when the vanilla texts could not be read, so that only the mods' texts are there. */
  hasVanillaTexts: boolean;
}
