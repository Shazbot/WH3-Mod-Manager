import { uncategorizedCategoryName } from "../categoryNames";

/**
 * The mod list is rendered in one of two shapes.
 *
 * `wide` is the historical single-list layout: one column each for order, the enabled checkbox,
 * thumbnail, pack name, human name, author, last updated and configuration.
 *
 * `compact` is used by the dual layout, where two lists share the width one used to have. It drops the
 * enabled checkbox column (clicking the row toggles the mod instead) and stacks human name, author and
 * pack name into a single cell. The configuration column is only present on the enabled-mods pane.
 */
export type ModListLayout = "wide" | "compact";

/** Everything a row needs that is cheaper to derive once for the whole list than per row. */
export type ModRowDatum = {
  mod: Mod;
  isAlwaysEnabled: boolean;
  decodedHumanName: string;
  decodedAuthor: string;
  customFolderPath?: string;
  hasDbCustomization: boolean;
  hasFlowCustomization: boolean;
  hasPackDataOverwrite: boolean;
  thumbnailSrc: string;
};

type GridClassOptions = {
  isAuthorEnabled: boolean;
  areThumbnailsEnabled: boolean;
  /** Whether the wide layout shows the Last Subscribed column. The compact layout ignores it. */
  isSubbedTimeEnabled: boolean;
  showConfigColumn: boolean;
  /** Whether the compact layout adds a remove button column after the configuration one. */
  showRemoveColumn?: boolean;
};

/**
 * The CSS grid template the header container and every row share. Column counts differ between the
 * variants, so each optional column adds a suffix that picks a matching template in index.css.
 */
export const getModListGridClass = (
  layout: ModListLayout,
  { isAuthorEnabled, areThumbnailsEnabled, isSubbedTimeEnabled, showConfigColumn, showRemoveColumn }: GridClassOptions,
) => {
  if (layout === "compact") {
    // Only the enabled pane has the remove column, and it always shows the configuration column too.
    if (showRemoveColumn && showConfigColumn) {
      return areThumbnailsEnabled ? "grid-mods-compact-thumbs-config-remove" : "grid-mods-compact-config-remove";
    }
    if (areThumbnailsEnabled && showConfigColumn) return "grid-mods-compact-thumbs-config";
    if (areThumbnailsEnabled) return "grid-mods-compact-thumbs";
    if (showConfigColumn) return "grid-mods-compact-config";
    return "grid-mods-compact";
  }

  return (
    "grid-mods" +
    (areThumbnailsEnabled ? "-thumbs" : "") +
    (isAuthorEnabled ? "-author" : "") +
    (isSubbedTimeEnabled ? "-subbed" : "")
  );
};

/** How far a load-order drop placeholder has to stretch to span the whole row. */
export const getModListGhostClass = (
  layout: ModListLayout,
  { isAuthorEnabled, areThumbnailsEnabled, isSubbedTimeEnabled, showConfigColumn, showRemoveColumn }: GridClassOptions,
) => {
  if (layout === "compact") {
    const columnCount =
      3 + (areThumbnailsEnabled ? 1 : 0) + (showConfigColumn ? 1 : 0) + (showConfigColumn && showRemoveColumn ? 1 : 0);
    return `grid-column-compact-${columnCount}`;
  }

  const columnCount = 6 + (areThumbnailsEnabled ? 1 : 0) + (isAuthorEnabled ? 1 : 0) + (isSubbedTimeEnabled ? 1 : 0);
  return `grid-column-${columnCount}`;
};

/** Re-exported for callers that already consume the category grouping helpers. */
export { uncategorizedCategoryName } from "../categoryNames";

/** A mod row, tagged so it can share the list with the category headers. */
export type ModListModRow = { kind: "mod" } & ModRowDatum;

/** The heading that opens a category's run of rows in the grouped list. */
export type ModListCategoryHeaderRow = {
  kind: "categoryHeader";
  category: string;
  /** Every mod the category holds after filtering, the enabled ones included. */
  modCount: number;
  /** How many of those are still switched off - the rows the heading opens. */
  notEnabledCount: number;
  isCollapsed: boolean;
};

export type ModListRow = ModListModRow | ModListCategoryHeaderRow;

/** Every category a mod belongs to, falling back to the uncategorized bucket. */
export const getModCategories = (mod: Mod) =>
  mod.categories && mod.categories.length > 0 ? mod.categories : [uncategorizedCategoryName];

/** Uncategorized leads, since it is the bucket rather than a name the user chose; the rest sort by name. */
const compareCategoryNames = (first: string, second: string) => {
  if (first === second) return 0;
  if (first === uncategorizedCategoryName) return -1;
  if (second === uncategorizedCategoryName) return 1;
  return first.localeCompare(second);
};

type CategoryGroupingOptions = {
  /**
   * Every mod the headings are drawn from, enabled ones included. It is wider than the rows on purpose:
   * a category whose mods have all been enabled keeps its heading, which is what leaves somewhere to
   * right click to switch them all back off.
   */
  categoryMods: Mod[];
  /** Mods that count as enabled when the always-enabled lock is active. */
  alwaysEnabledModNames: Set<string>;
  /** When true, always-enabled mods count as enabled only when their own flag is set. */
  canDisableAlwaysEnabledMods?: boolean;
  collapsedCategories: Set<string>;
};

type CategoryCounts = { modCount: number; notEnabledCount: number };

/**
 * Interleaves category headings into a list of mod rows.
 *
 * A mod carries a list of categories rather than one, so it shows up under each of them - the same way
 * the categories tab lists it. Rows keep the order they came in with inside their category, which is
 * whatever the list is currently sorted by. A collapsed category renders as its heading alone, and a
 * heading counts every mod of its category either way.
 */
export const groupModRowsByCategory = (
  rows: ModListModRow[],
  {
    categoryMods,
    alwaysEnabledModNames,
    canDisableAlwaysEnabledMods = false,
    collapsedCategories,
  }: CategoryGroupingOptions,
): ModListRow[] => {
  const rowsByCategory = new Map<string, ModListModRow[]>();
  for (const row of rows) {
    for (const category of getModCategories(row.mod)) {
      const categoryRows = rowsByCategory.get(category);
      if (categoryRows) categoryRows.push(row);
      else rowsByCategory.set(category, [row]);
    }
  }

  const countsByCategory = new Map<string, CategoryCounts>();
  for (const mod of categoryMods) {
    const isEnabled = mod.isEnabled || (!canDisableAlwaysEnabledMods && alwaysEnabledModNames.has(mod.name));
    for (const category of getModCategories(mod)) {
      const counts = countsByCategory.get(category) ?? { modCount: 0, notEnabledCount: 0 };
      counts.modCount += 1;
      if (!isEnabled) counts.notEnabledCount += 1;
      countsByCategory.set(category, counts);
    }
  }

  // The two lists are derived separately, so a row whose mod fell out of the wider one would otherwise
  // take its whole category down with it.
  for (const [category, categoryRows] of rowsByCategory) {
    if (!countsByCategory.has(category))
      countsByCategory.set(category, { modCount: categoryRows.length, notEnabledCount: categoryRows.length });
  }

  return Array.from(countsByCategory.entries())
    .sort(([firstCategory], [secondCategory]) => compareCategoryNames(firstCategory, secondCategory))
    .flatMap(([category, counts]): ModListRow[] => {
      const isCollapsed = collapsedCategories.has(category);
      const header: ModListCategoryHeaderRow = {
        kind: "categoryHeader",
        category,
        modCount: counts.modCount,
        notEnabledCount: counts.notEnabledCount,
        isCollapsed,
      };
      return isCollapsed ? [header] : [header, ...(rowsByCategory.get(category) ?? [])];
    });
};
