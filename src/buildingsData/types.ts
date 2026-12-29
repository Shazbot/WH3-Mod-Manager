/**
 * Types for the Buildings panel.
 *
 * Split from `data.ts` / `derive.ts` so `src/globalTypes.ts` can alias the payload shapes into the
 * global namespace without dragging the builders in, and so the renderer can import the derivation
 * types without importing anything that touches electron.
 */

// ---------------------------------------------------------------------------
// Rows, parsed
// ---------------------------------------------------------------------------

export interface BuildingVariantRow {
  building: string;
  culture: string;
  subculture: string;
  faction: string;
  description?: string;
  shortDescription?: string;
  icon?: string;
  disables: boolean;
  displayTooltip: boolean;
  frameOverride?: string;
  /** How specific this variant is: 4*faction + 2*subculture + 1*culture. */
  specificity: number;
  /** Complete source row, retained so editing one column can write a faithful override row. */
  rawValues?: Record<string, string>;
}

/** One pickable `ui/buildings/icons` asset for the culture-variant icon editor. */
export interface BuildingsIconOption {
  /** The bare file name written to `building_culture_variants_tables.icon`. */
  name: string;
  /** The pack-relative path, retained as the stable React key and for searching. */
  path: string;
  /** Asset-protocol URL for the icon bytes. */
  iconUrl: string;
}

export interface RegionSlot {
  campaign: string;
  region: string;
  slotTemplate: string;
  slotType: string;
  /** Internal row identity; the extracted startpos table itself has no index column. */
  id: string;
  /** True when this slot came from the selected faction's foreign/allied slot set. */
  isForeignSlot?: boolean;
  /** The `slot_sets` row this slot came from, for a foreign slot. */
  slotSet?: string;
}

export interface BuildingEffectRow {
  building: string;
  effectKey: string;
  scope: string;
  value: number;
  /** Localised through `effects_description_<key>` with the value substituted. */
  localizedKey: string;
  /** The `effects_tables.icon` file name, before the folder prefix. */
  icon?: string;
  /** Set by the main process to a `whmm://icon/...` URL, when the icon was found. */
  iconUrl?: string;
}

export interface BuildingUnitRow {
  unitKey: string;
  localizedName: string;
  /** Pack-relative unit card path; the main process turns it into `cardUrl`. */
  cardPath?: string;
  /** Set by the main process to a `whmm://icon/...` URL, when the card was found. */
  cardUrl?: string;
  /** Only set for recruitment rows that restrict themselves to one faction. */
  faction?: string;
  xp?: number;
  /** Only set for garrison rows. */
  unitGroup?: string;
  priority?: number;
}

// ---------------------------------------------------------------------------
// Picker options
// ---------------------------------------------------------------------------

export interface BuildingsOption {
  key: string;
  localizedName: string;
}

export interface BuildingsRegionOption extends BuildingsOption {
  campaigns: string[];
}

/**
 * One `slot_sets_tables.type`, with the filter values its buildings actually name.
 *
 * A foreign slot type is browsed on its own, without a region, so the culture/subculture/faction
 * dropdowns are narrowed to what its chains mention - through a culture variant or an availability
 * row - rather than listing every faction in the game.
 */
export interface BuildingsForeignSlotTypeOption extends BuildingsOption {
  /** Every distinct slot template the type's sets offer, combined. */
  slotTemplates: string[];
  cultures: string[];
  subcultures: string[];
  factions: string[];
}

export interface BuildingsFactionOption extends BuildingsOption {
  subculture: string;
  culture: string;
  militaryGroup: string;
  isQuestFaction: boolean;
  isRebel: boolean;
  /** Folder from `factions_tables.flags_path`; the map appends `mon_64.png`. */
  flagPath?: string;
}

export interface BuildingsEffectOption extends BuildingsOption {
  /**
   * Whether some building already has this effect.
   *
   * Only these carry a localised name and a registered icon: their descriptions are held because a
   * pending effect row has to be localised after the loc tries are released, and the other ~13k are
   * left as bare keys rather than inflating the disk cache. The picker defaults to these.
   */
  usedByBuildings: boolean;
  /** Most frequent non-empty scope in `building_effects_junction_tables`; alphabetical on a tie. */
  preferredScope?: string;
}

// ---------------------------------------------------------------------------
// Query and view
// ---------------------------------------------------------------------------

/**
 * Which family of slots the board is browsing.
 *
 * `normal` is a region's own slots; `undercity` is one `slot_sets_tables.type`, granted by a slot
 * set rather than by a region; `horde` is the slots a military force type carries with its army.
 * Neither of the latter two has a region or a settlement type.
 */
export type BuildingsBoardMode = "normal" | "undercity" | "horde";

export interface BuildingsRegionQuery {
  /** Absent means `normal`, so a query written before modes existed still resolves. */
  mode?: BuildingsBoardMode;
  campaign: string;
  region: string;
  /**
   * Browse one `slot_sets_tables.type` instead of a region.
   *
   * Foreign slots belong to a slot set rather than to a region, so when this is set the region is
   * ignored: the board shows every chain the type's slot templates permit, in any region.
   */
  foreignSlotType?: string;
  settlementType?: string;
  culture?: string;
  subculture?: string;
  faction?: string;
  /** The imported extended-map primary building, used to resolve active slot count. */
  primaryBuilding?: string;
  includeHiddenInUi?: boolean;
  includeHiddenSets?: boolean;
  includeLevelsWithoutVariant?: boolean;
  /** Show the level-0 ruin state of settlement and port chains, which the game's browser hides. */
  includeRuinLevels?: boolean;
  /** Show levels bound to no building set, which the game has no band to draw them in. */
  includeUnbandedLevels?: boolean;
  /** Show chains whose levels name only cultures other than the selected one. */
  includeOtherCultureChains?: boolean;
  /** Show chains a shared chain set offers but no availability set names, which the game gives nobody. */
  includeChainsWithoutAvailability?: boolean;
}

export interface BuildingsTile {
  levelKey: string;
  chainKey: string;
  /** The `building_chains_tables.building_superchain` key for this level's chain. */
  superChainKey?: string;
  setKey: string;
  /** Pack containing the effective culture-variant row used by this tile. */
  cloneSourcePackPath?: string;
  level: number;
  /**
   * Which row of the board the tile sits on, 0 at the bottom.
   *
   * Not the same as `level`. The game lays the y-axis out by *primary settlement tier*: a secondary
   * building sits on the row of the primary level it requires, so a barracks needing settlement
   * level 2 lines up with settlement level 2 whatever its own level is. Only the settlement and port
   * chains themselves are placed by their own level, their first tier landing on row 0.
   */
  tierRow: number;
  /** Display tier as a roman numeral; primary/port DB levels are already one-based. */
  romanNumeral: string;
  /** Complete `building_levels_tables` row, used when inserting a level or moving its board tier. */
  levelRowValues?: Record<string, string>;
  createTime: number;
  createCost: number;
  upkeepCost: number;
  foodCost: number;
  developmentPointCost: number;
  onlyInCapital: boolean;
  factionUnique: boolean;
  visibleInUi: boolean;
  instanceKey?: string;
  instanceLimit?: number;
  title: string;
  shortDescription?: string;
  longDescription?: string;
  /** Set by the main process to a `whmm://icon/...` URL. */
  iconUrl?: string;
  iconPath?: string;
  variant?: BuildingVariantRow;
  variantCount: number;
  /**
   * DLC the game needs owned before it shows this level, from the chain's and the level's own
   * ownership content pack rows. The board marks these; it cannot know what a player owns.
   */
  ownershipContentPacks?: string[];
  effects: BuildingEffectRow[];
  garrison: BuildingUnitRow[];
  recruitable: BuildingUnitRow[];
  /** Every effective recruitment row on this level, including unlocks repeated by higher tiers. */
  recruitableRows?: BuildingUnitRow[];
  /** Placed in this region by the campaign's start pos. */
  isExistingInRegion: boolean;
  /** Shown only because `includeLevelsWithoutVariant` is on. */
  hasNoVariant: boolean;
  /** The level-0 state of a settlement or port chain: what the slot holds once razed. */
  isRuin: boolean;
  /** Primary and port chains use their DB level directly for both row and displayed tier. */
  isSettlementOrPort: boolean;
  isDuplicatedAcrossSets: boolean;
  isForeignSlot: boolean;
  /** Slot types that expose this chain in the current board. Used by the extended map editor. */
  slotTypes?: string[];
  /** Slot templates that expose this chain in the current board. Used to keep resource slots exact. */
  slotTemplates?: string[];
}

export interface BuildingsChainColumn {
  chainKey: string;
  localizedName: string;
  sortOrder: number;
  /** Ascending by level; the board renders them bottom-up. */
  tiles: BuildingsTile[];
  /** Why this chain is in the view, for debugging a mismatch against the game. */
  sources: string[];
}

export interface BuildingsSetBand {
  setKey: string;
  /** Pack containing the effective set row used by the Buildings tab's clone action. */
  cloneSourcePackPath?: string;
  localizedName: string;
  colourR: number;
  colourG: number;
  colourB: number;
  sortOrder: number;
  showInUi: boolean;
  columns: BuildingsChainColumn[];
}

export interface BuildingsUpgradeEdge {
  fromLevelKey: string;
  toLevelKey: string;
  /** The raw junction row, so the direction can be re-read if the level numbers mislead. */
  raw?: { from: string; to: string };
  isImplicit: boolean;
}

export interface BuildingsRegionView {
  query: BuildingsRegionQuery;
  /** Asset protocol URL for the shared vanilla frame drawn beneath each building icon. */
  buildingFrameUrl?: string;
  bands: BuildingsSetBand[];
  edges: BuildingsUpgradeEdge[];
  /**
   * Cultures this query would leave with an empty board, so the picker can mark and demote them.
   *
   * Populated on the horde board only: most of the game's cultures have no horde at all, and a
   * culture the board shows nothing for is otherwise indistinguishable from one it does. A region
   * board has a chain for every culture somewhere, and the undercity picker is already narrowed to
   * the cultures its slot type names.
   */
  culturesWithoutChains?: string[];
  /** Distinct settlement types the available chains bind to; empty means: hide the dropdown. */
  settlementTypeOptions: BuildingsOption[];
  /** True when the selected culture has no chain assigned to any settlement type. */
  settlementTypeDisabled: boolean;
  /** Levels a `disables` culture variant removed, with the variant that did it. */
  disabledLevels: Array<{ levelKey: string; variant: BuildingVariantRow }>;
  /** Levels placed in this region by the campaign's start pos. */
  existingBuildings: string[];
  slotTemplates: RegionSlot[];
  /** Maximum active settlement slots for the queried primary building, when available. */
  maxSlotCount?: number;
}

// ---------------------------------------------------------------------------
// IPC payloads
// ---------------------------------------------------------------------------

export interface BuildingsCatalog {
  campaigns: BuildingsOption[];
  regions: BuildingsRegionOption[];
  cultures: BuildingsOption[];
  subcultures: Array<BuildingsOption & { culture: string }>;
  factions: BuildingsFactionOption[];
  settlementTypes: BuildingsOption[];
  /** Every foreign slot type, with the filter values its buildings name. */
  foreignSlotTypes: BuildingsForeignSlotTypeOption[];
  /** Options for the recruitment and garrison editors. */
  units: BuildingsOption[];
  unitGroups: BuildingsOption[];
  /** Unit key -> armed-citizenry groups that contain that unit. */
  unitGroupsByUnit: Record<string, string[]>;
  /** Every effective culture variant row, grouped by building level key. */
  cultureVariantsByBuilding: Record<string, BuildingVariantRow[]>;
  /** Every icon found under `ui/buildings/icons/`, with bytes registered for the renderer. */
  buildingIcons: BuildingsIconOption[];
  effects: BuildingsEffectOption[];
  effectScopes: string[];
  /** Every building chain key, sorted. The CAI clone picker's options. */
  chainKeys: string[];
  /** Where the vanilla DB tables live, so the renderer never joins paths itself. */
  dbPackPath: string;
  /** Per buildings table, the schema its new rows have to be written with. */
  tableSchemas: Record<string, import("../packFileTypes").DBVersion>;
  moddersPrefix: string;
  nextNumericIds: Record<string, number>;
}

export interface BuildingsCatalogResponse {
  success: boolean;
  error?: string;
  catalog?: BuildingsCatalog;
}

export interface BuildingsRegionViewResponse {
  success: boolean;
  error?: string;
  view?: BuildingsRegionView;
  /**
   * Problems with the pending rows, checked against the data they will land in. Rides this response
   * because it is already the call that carries the pending rows to main on every edit. The catalog is its own call
   * (`getBuildingsCatalog`), so a board answer stays small.
   */
  rowIssues?: import("./validate").BuildingsRowIssue[];
}

/** The filters of the map's Landmarks view. An absent culture, subculture or faction means all. */
export interface BuildingsLandmarksQuery {
  campaign: string;
  culture?: string;
  subculture?: string;
  faction?: string;
  includeSettlementsAndPorts: boolean;
}

/** Who gets a version of a landmark level, whatever the filters. */
export interface LandmarkAudience {
  isEveryone: boolean;
  /** Whole cultures and subcultures where all their factions get it, else factions. Empty when nobody does. */
  entries: Array<BuildingsOption & { kind: "culture" | "subculture" | "faction" }>;
}

/** What one culture variant makes of a landmark level. */
export type LandmarkVersion = Pick<
  BuildingsTile,
  "title" | "shortDescription" | "longDescription" | "iconPath" | "iconUrl" | "variant"
> & { audience: LandmarkAudience };

export interface LandmarkLevel {
  /** The versions the filter's factions get, the one most of them get first. Never empty. */
  versions: LandmarkVersion[];
  /** Whether factions outside the filter get yet another version. */
  hasOtherVersions: boolean;
  /** Whether the level needs exactly the filter's faction, or with no faction its subculture. False with neither. */
  isSpecific: boolean;
}

/** A region with the levels of the buildings only it offers: chains in board order, each chain's levels ascending. */
export interface BuildingsLandmarkRegion {
  region: string;
  tiles: BuildingsTile[];
  /** By level key. */
  levels: Record<string, LandmarkLevel>;
}

/** The landmarks of one culture, subculture or faction: those that need exactly it, and all it gets when picked. */
export type LandmarkCount = { own: number; total: number };

/** Every culture, subculture and faction's landmarks in the campaign by key, whatever of them is picked. */
export type LandmarkCounts = Record<"cultures" | "subcultures" | "factions", Record<string, LandmarkCount>>;

export interface BuildingsLandmarksResponse {
  success: boolean;
  error?: string;
  /** The strategic location marker, when a pack holds it. */
  iconUrl?: string;
  regions?: BuildingsLandmarkRegion[];
  counts?: LandmarkCounts;
}

/** A chain's CAI rows, fetched only when the user asks to clone them. */
export interface BuildingsCaiRowsResponse {
  success: boolean;
  error?: string;
  /** Table name -> whole rows. Empty when the chain has no CAI data of its own. */
  rowsByTable?: Record<string, Array<Record<string, string>>>;
  superChain?: string;
}
