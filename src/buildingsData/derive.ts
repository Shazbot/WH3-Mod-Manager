/**
 * What is left of the board derivation after it moved to the backend (S3d-2): `boardModeOf` for the renderer.
 * The board itself (`resolveRegionBuildings` and friends) is `native/crates/whmm-features/src/buildings/derive.rs`.
 */
import type { BuildingsBoardMode, BuildingsRegionQuery } from "./types";

/**
 * Which slot family the query is browsing.
 *
 * `mode` is authoritative; a query written before it existed said "browse foreign slots" simply by
 * naming a type, so that still resolves to `undercity`.
 */
export const boardModeOf = (query: BuildingsRegionQuery): BuildingsBoardMode =>
  query.mode ?? (query.foreignSlotType ? "undercity" : "normal");
