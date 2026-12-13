type Change<T> = { before: T; after: T };
export interface CampaignEditBuildingSlot {
  building: string;
  type: string;
  template: string;
}
export interface CampaignEditAction {
  type: string;
  region?: string;
  slotIndex?: number;
  /** A building slot for `set_building`; the relation fields of `faction` towards `targetFaction` for `set_diplomacy`. */
  before?: CampaignEditBuildingSlot | string[];
  after?: CampaignEditBuildingSlot | string[];
  faction?: string;
  targetFaction?: string;
  characterId?: number;
  unitId?: number;
  changes?: Partial<Record<"x" | "y" | "rank" | "subtype" | "xp" | "health" | "unit_key", Change<number | string>>>;
}

/** Edits to write into a save; the JSON shape `native/crates/whmm-esf/src/edit/campaign_edits.rs` reads. */
export interface CampaignSaveEdits {
  /** Region key -> new owner faction key (null = abandoned). */
  ownership?: Record<string, string | null>;
  actions: CampaignEditAction[];
  /** Campaign turn stamped into new vassal treaties; without it the Rust port uses the highest treaty turn in the save (at least 1). */
  turn?: number;
}
