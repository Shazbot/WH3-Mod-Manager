import type { SupportedGames } from "./supportedGames";

/**
 * Main-only: the part of a mod scan that is still TypeScript's. No Electron imports.
 * Which scan may publish, the first-run import callback and the folder watchers are Rust's
 * (`native/crates/whmm-backend/src/app/scan.rs`, `watchers.rs`).
 */

export interface ScanTailRun {
  readonly id: number;
  /** The game the run started with; everything it does after its first await uses this one. */
  readonly game: SupportedGames;
  /** True while no newer scan has started and the current game is still the run's game. */
  isCurrent(): boolean;
}
