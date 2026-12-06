import { gameToTablesWithNumericIds, getDBFieldsReferencedByForGame, getReferencesForGame } from "../../../src/schema";
import type { SupportedGames } from "../../../src/supportedGames";

/** Test-only TypeScript producer pinned against Rust's Deep Clone reference payload. */
export const tsDeepCloneReferences = async (game: SupportedGames) => ({
  referencedColumnsByTable: await getReferencesForGame(game),
  reverseReferencesByTable: await getDBFieldsReferencedByForGame(game),
  numericIdFieldByTable: gameToTablesWithNumericIds[game] || {},
});
