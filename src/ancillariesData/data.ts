/**
 * What the renderer shares with the edit store of the Ancillaries tab: the key columns, the loc keys of an ancillary's
 * texts and the uniqueness colour. The data itself (rows, texts, sorts, catalog, detail, validation) is built in the
 * backend (`whmm-features/src/ancillaries/`).
 */
import type { AncillaryUniquenessGrouping } from "./types";

/**
 * The key columns per table, used to find the pending row an edit updates.
 *
 * `ancillary_to_effects_tables` is keyed on `(ancillary, effect)` and *not* `effect_scope`: a row
 * with the same pair replaces both the scope and the value, and no pack can ever remove one.
 */
export const ANCILLARY_TABLE_KEY_COLUMNS: Record<string, string[]> = {
  ancillaries_tables: ["key"],
  ancillary_info_tables: ["ancillary"],
  ancillary_types_tables: ["type"],
  ancillary_uniqueness_groupings_tables: ["group_key"],
  ancillaries_categories_tables: ["category"],
  ancillaries_subcategories_tables: ["subcategory"],
  ancillary_to_effects_tables: ["ancillary", "effect"],
  effects_tables: ["effect"],
};

export const ancillaryNameLocKey = (key: string) => `ancillaries_onscreen_name_${key}`;
export const ancillaryExplanationLocKey = (key: string) => `ancillaries_explanation_text_${key}`;
export const ancillaryColourTextLocKey = (key: string) => `ancillaries_colour_text_${key}`;
export const ancillaryUniquenessColor = (grouping: AncillaryUniquenessGrouping) =>
  `rgb(${grouping.color.r}, ${grouping.color.g}, ${grouping.color.b})`;
