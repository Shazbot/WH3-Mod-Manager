//! `buildBuildingsData` (`src/buildingsData/data.ts`): the merged table rows and a loc lookup become the indexed
//! [`BuiltBuildingsData`]. Display sorts that use `localeCompare` use the compat collation (`whmm_core::collation`);
//! `.sort()` without a comparator is the UTF-16 order; `Number()` is [`js_number`]; records are [`JsRecord`]s so the
//! key order of the JSON is the one JS gives.
use super::extract::{variant_loc_key, variant_name_loc_key, KEY_COLUMNS, BUILDINGS_TABLES};
use super::js_trim;
use super::types::*;
use super::{JsRecord, Num};
use crate::effects::{format_effect_localization, get_raw_effect_localization, js_number, strip_loc_img_tags};
use crate::unit_viewer::extract::{Chunk, Row};
use crate::visuals::{resolve_text_replacements, OrderedSet};
use std::cmp::Ordering;
use std::sync::Arc;
use std::collections::{HashMap, HashSet};
use whmm_core::collation;
use whmm_core::js::{cmp_utf16, lower, number_to_string};

pub type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

pub const HIDDEN_BUILDING_CHAIN_PREFIX: &str = "wh_main_horde_";
pub const ROGUE_PORT_BUILDING_CHAIN: &str = "wh2_main_rogue_port";
pub const ROGUE_BUILDING_AVAILABILITY_SET: &str = "wh2_main_bas_rogue";
pub const CHAOS_HORDE_BUILDING_CHAIN_PREFIX: &str = "wh_main_horde_chaos_";
pub const CHAOS_HORDE_BUILDING_AVAILABILITY_SET: &str = "wh_main_bas_chs";

/// `AVAILABILITY_SET_BY_CHAIN_PREFIX`.
pub const AVAILABILITY_SET_BY_CHAIN_PREFIX: [(&str, &str); 1] = [(CHAOS_HORDE_BUILDING_CHAIN_PREFIX, CHAOS_HORDE_BUILDING_AVAILABILITY_SET)];

/// `BUILDINGS_NUMERIC_ID_COLUMNS`, in the TypeScript record's order.
pub const NUMERIC_ID_COLUMNS: [(&str, &str); 5] = [
    ("building_units_allowed_tables", "key"),
    ("building_level_armed_citizenry_junctions_tables", "id"),
    ("armed_citizenry_units_to_unit_groups_junctions_tables", "id"),
    ("building_chain_availabilities_tables", "id"),
    ("slot_set_items_tables", "id"),
];

/// The table files per table (references), in merge order.
pub type Tables<'a> = Vec<Vec<&'a Chunk>>;

pub fn tables_of(chunks: &[Vec<Chunk>]) -> Tables<'_> {
    chunks.iter().map(|t| t.iter().collect()).collect()
}

fn table_pos(name: &str) -> usize {
    BUILDINGS_TABLES.iter().position(|t| *t == name).unwrap_or_else(|| panic!("unknown Buildings table {name}"))
}

/// `dedupeRowsByKey`: the first position of a key, the last row; the key is the raw (untrimmed) key cells.
pub fn rows_of<'a>(tables: &Tables<'a>, name: &str) -> Vec<Row<'a>> {
    let table = table_pos(name);
    let keys = KEY_COLUMNS[table];
    let mut position: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Row<'a>> = Vec::new();
    for chunk in &tables[table] {
        let key_cols: Vec<Option<&Vec<String>>> =
            keys.iter().map(|k| chunk.cols.iter().position(|c| c == k).map(|i| &chunk.data[i])).collect();
        for r in 0..chunk.rows {
            let row = Row { chunk: *chunk, row: r };
            let mut key = String::new();
            for (i, col) in key_cols.iter().enumerate() {
                if i > 0 {
                    key.push('|');
                }
                if let Some(col) = col {
                    key.push_str(&col[r]);
                }
            }
            match position.get(&key) {
                Some(&i) => out[i] = row,
                None => {
                    position.insert(key, out.len());
                    out.push(row);
                }
            }
        }
    }
    out
}

fn str_<'a>(row: &Row<'a>, column: &str) -> &'a str {
    js_trim(row.s(column))
}

/// `num(row, column)`: `Number(cell)` when finite, else 0.
fn num(row: &Row<'_>, column: &str) -> f64 {
    match row.get(column).and_then(js_number) {
        Some(v) if v.is_finite() => v,
        _ => 0.0,
    }
}

fn boolean(row: &Row<'_>, column: &str, fallback: bool) -> bool {
    let value = lower(str_(row, column));
    if value.is_empty() {
        return fallback;
    }
    value == "true" || value == "1"
}

fn optional(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// `a - b` as a sort comparator result (NaN counts as equal).
fn diff(a: f64, b: f64) -> Ordering {
    let d = a - b;
    if d > 0.0 {
        Ordering::Greater
    } else if d < 0.0 {
        Ordering::Less
    } else {
        Ordering::Equal
    }
}

/// `isIgnoredCampaignType`.
pub fn is_ignored_campaign_type(campaign: &str) -> bool {
    lower(js_trim(campaign)) == "wh3_main_prologue"
}

/// `readSetColour`.
fn read_set_colour(row: &Row<'_>) -> (f64, f64, f64) {
    let hex_cell = str_(row, "colour_hex");
    let hex = hex_cell.strip_prefix('#').unwrap_or(hex_cell);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        let part = |i: usize| f64::from(u8::from_str_radix(&hex[i..i + 2], 16).unwrap_or(0));
        return (part(0), part(2), part(4));
    }
    if row.get("colour_r").is_some() || row.get("colour_g").is_some() || row.get("colour_b").is_some() {
        return (num(row, "colour_r"), num(row, "colour_g"), num(row, "colour_b"));
    }
    (90.0, 90.0, 90.0)
}

/// `variantSpecificity`.
fn variant_specificity(culture: &str, subculture: &str, faction: &str) -> f64 {
    (if faction.is_empty() { 0.0 } else { 4.0 }) + (if subculture.is_empty() { 0.0 } else { 2.0 }) + (if culture.is_empty() { 0.0 } else { 1.0 })
}

/// The text of a row's own cells as a record (column order).
pub fn row_record(row: &Row<'_>) -> JsRecord<String> {
    let mut out = JsRecord::new();
    for (c, d) in row.chunk.cols.iter().zip(&row.chunk.data) {
        out.insert(c, d[row.row].clone());
    }
    out
}

fn localize(get: GetLoc<'_>, key: &str) -> Option<String> {
    let localized = get(key).filter(|t| !t.is_empty())?;
    let resolved = match resolve_text_replacements(Some(&localized), get) {
        Some(r) if !r.is_empty() => r,
        _ => localized,
    };
    let stripped = strip_loc_img_tags(&resolved);
    (!stripped.is_empty()).then_some(stripped)
}

fn push_to<V>(record: &mut JsRecord<Vec<V>>, key: &str, value: V) {
    record.get_or_insert_with(key, Vec::new).push(value);
}

fn by_name_then_key(a: (&str, &str), b: (&str, &str)) -> Ordering {
    collation::compare(a.0, b.0).then_with(|| collation::compare(a.1, b.1))
}

/// `Number.isSafeInteger`.
fn is_safe_integer(v: f64) -> bool {
    v.is_finite() && v.fract() == 0.0 && v.abs() <= 9_007_199_254_740_991.0
}

pub fn build_data(tables: &Tables<'_>, get: GetLoc<'_>) -> BuiltBuildingsData {
    // --- chains and superchains
    let mut chains: JsRecord<BuildingChainRow> = JsRecord::new();
    let mut super_chains: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "building_chains_tables") {
        let key = str_(&row, "key");
        if key.is_empty() {
            continue;
        }
        let super_chain = str_(&row, "building_superchain");
        chains.insert(
            key,
            BuildingChainRow {
                key: key.to_string(),
                super_chain: super_chain.to_string(),
                chain_category: optional(str_(&row, "chain_category")),
                sort_order: Num(num(&row, "optional_sort_order")),
                tier_icon: optional(str_(&row, "optional_tier_icon")),
                can_be_dismantled: boolean(&row, "can_be_dismantled", true),
                is_foreign_slot_chain: boolean(&row, "is_foreign_slot_chain", false),
                localized_name: localize(get, &format!("building_chains_encyclopedia_name_{key}")).unwrap_or_else(|| key.to_string()),
                tooltip: localize(get, &format!("building_chains_chain_tooltip_{key}")),
            },
        );
        if !super_chain.is_empty() {
            push_to(&mut super_chains, super_chain, key.to_string());
        }
    }

    // --- levels
    let mut levels_by_key: JsRecord<BuildingLevelRow> = JsRecord::new();
    let mut level_keys_by_chain: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "building_levels_tables") {
        let level_key = str_(&row, "level_name");
        if level_key.is_empty() {
            continue;
        }
        let chain = str_(&row, "chain");
        levels_by_key.insert(
            level_key,
            BuildingLevelRow {
                level_key: level_key.to_string(),
                chain: chain.to_string(),
                level: Num(num(&row, "level")),
                create_time: Num(num(&row, "create_time")),
                create_cost: Num(num(&row, "create_cost")),
                upkeep_cost: Num(num(&row, "upkeep_cost")),
                food_cost: Num(num(&row, "food_cost")),
                development_point_cost: Num(num(&row, "development_point_cost")),
                only_in_capital: boolean(&row, "only_in_capital", false),
                faction_unique: boolean(&row, "faction_unique", false),
                visible_in_ui: boolean(&row, "visible_in_ui", true),
                primary_slot_level_requirement: Num(num(&row, "primary_slot_building_building_level_requirement")),
                instance_key: optional(str_(&row, "building_instance_key")),
                commodity: optional(str_(&row, "commodity")),
                resource_requirement: optional(str_(&row, "resource_requirement")),
                religion_requirement: optional(str_(&row, "religion_requirement")),
                raw_values: Arc::new(row_record(&row)),
            },
        );
        if !chain.is_empty() {
            push_to(&mut level_keys_by_chain, chain, level_key.to_string());
        }
    }
    for keys in level_keys_by_chain.values_mut() {
        keys.sort_by(|a, b| {
            let level = |k: &String| levels_by_key.get(k).map_or(f64::NAN, |l| l.level.0);
            diff(level(a), level(b))
        });
    }

    // --- culture variants
    let mut variants_by_level: JsRecord<Vec<BuildingVariantRow>> = JsRecord::new();
    let mut variant_loc: JsRecord<VariantLoc> = JsRecord::new();
    for row in rows_of(tables, "building_culture_variants_tables") {
        let building = str_(&row, "building");
        if building.is_empty() {
            continue;
        }
        let (culture, subculture, faction) = (str_(&row, "culture"), str_(&row, "subculture"), str_(&row, "faction"));
        let description = optional(str_(&row, "description"));
        let short_description = optional(str_(&row, "short_description"));
        push_to(
            &mut variants_by_level,
            building,
            BuildingVariantRow {
                building: building.to_string(),
                culture: culture.to_string(),
                subculture: subculture.to_string(),
                faction: faction.to_string(),
                description: description.clone(),
                short_description: short_description.clone(),
                icon: optional(str_(&row, "icon")),
                disables: boolean(&row, "disables", false),
                display_tooltip: boolean(&row, "display_tooltip", true),
                frame_override: optional(str_(&row, "building_frame_override")),
                specificity: Num(variant_specificity(culture, subculture, faction)),
                raw_values: Arc::new(row_record(&row)),
            },
        );
        variant_loc.insert(
            &variant_loc_key(building, culture, subculture, faction),
            VariantLoc {
                name: localize(get, &variant_name_loc_key(building, culture, subculture, faction)),
                short: short_description
                    .as_ref()
                    .and_then(|s| localize(get, &format!("building_short_description_texts_short_description_{s}"))),
                long: description.as_ref().and_then(|d| localize(get, &format!("building_description_texts_description_{d}"))),
            },
        );
    }

    // --- instances
    let mut instances: JsRecord<Num> = JsRecord::new();
    for row in rows_of(tables, "building_instances_tables") {
        let key = str_(&row, "key");
        if !key.is_empty() {
            instances.insert(key, Num(num(&row, "num_instances")));
        }
    }

    // --- sets
    let mut sets: JsRecord<BuildingSetRow> = JsRecord::new();
    for row in rows_of(tables, "building_sets_tables") {
        let key = str_(&row, "key");
        if key.is_empty() {
            continue;
        }
        let (r, g, b) = read_set_colour(&row);
        sets.insert(
            key,
            BuildingSetRow {
                key: key.to_string(),
                icon: optional(str_(&row, "icon")),
                sort_order: Num(num(&row, "sort_order")),
                colour_r: Num(r),
                colour_g: Num(g),
                colour_b: Num(b),
                show_in_ui: boolean(&row, "show_in_ui", true),
                localized_name: localize(get, &format!("building_sets_onscreen_name_{key}")).unwrap_or_else(|| key.to_string()),
            },
        );
    }
    let set_bindings: Vec<BuildingSetBinding> = rows_of(tables, "building_set_to_building_junctions_tables")
        .iter()
        .map(|row| BuildingSetBinding {
            chain: optional(str_(row, "building_chain")),
            level: optional(str_(row, "building_level")),
            set: str_(row, "building_set").to_string(),
            exclude: boolean(row, "exclude", false),
        })
        .collect();

    // --- chain sets
    let mut chain_set_parents: JsRecord<Option<String>> = JsRecord::new();
    for row in rows_of(tables, "building_chain_sets_tables") {
        let key = str_(&row, "key");
        if !key.is_empty() {
            chain_set_parents.insert(key, optional(str_(&row, "parent_set")));
        }
    }
    let mut chain_set_items: JsRecord<Vec<ChainSetItem>> = JsRecord::new();
    for row in rows_of(tables, "building_chain_set_items_tables") {
        let set = str_(&row, "set");
        if set.is_empty() {
            continue;
        }
        push_to(
            &mut chain_set_items,
            set,
            ChainSetItem {
                set: set.to_string(),
                chain: optional(str_(&row, "chain")),
                super_chain: optional(str_(&row, "super_chain")),
                remove: boolean(&row, "remove", false),
            },
        );
    }

    // --- slot templates
    let mut permitted_by_template: JsRecord<Vec<PermittedChainRow>> = JsRecord::new();
    for row in rows_of(tables, "slot_template_permitted_building_chains_tables") {
        let slot_template = str_(&row, "slot_template");
        if slot_template.is_empty() {
            continue;
        }
        push_to(
            &mut permitted_by_template,
            slot_template,
            PermittedChainRow {
                slot_template: slot_template.to_string(),
                chain: optional(str_(&row, "chain")),
                chain_set: optional(str_(&row, "chain_set")),
                super_chain: optional(str_(&row, "super_chain")),
                remove: boolean(&row, "remove", false),
            },
        );
    }
    let mut super_chains_by_template: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "slot_template_to_building_superchain_junctions_tables") {
        let slot_template = str_(&row, "slot_template");
        let super_chain = str_(&row, "building_superchain");
        if !slot_template.is_empty() && !super_chain.is_empty() {
            push_to(&mut super_chains_by_template, slot_template, super_chain.to_string());
        }
    }

    let mut region_slot_templates: JsRecord<Vec<RegionSlot>> = JsRecord::new();
    for (index, row) in rows_of(tables, "start_pos_region_slot_templates_tables").iter().enumerate() {
        let campaign = str_(row, "campaign");
        let region = str_(row, "region");
        if campaign.is_empty() || region.is_empty() || is_ignored_campaign_type(campaign) {
            continue;
        }
        let id = str_(row, "id");
        push_to(
            &mut region_slot_templates,
            &format!("{campaign}|{region}"),
            RegionSlot {
                campaign: campaign.to_string(),
                region: region.to_string(),
                slot_template: str_(row, "slot_template").to_string(),
                slot_type: str_(row, "slot_type").to_string(),
                id: if id.is_empty() { index.to_string() } else { id.to_string() },
                is_foreign_slot: None,
                slot_set: None,
            },
        );
    }

    // Foreign/allied slots: the region row names a slot set, whose items name the templates.
    struct SlotItem {
        id: String,
        slot_template: String,
        slot_type: String,
    }
    let mut slot_items_by_set: JsRecord<Vec<SlotItem>> = JsRecord::new();
    for row in rows_of(tables, "slot_set_items_tables") {
        let slot_set = str_(&row, "slot_set");
        let slot_template = str_(&row, "slot_template");
        if slot_set.is_empty() || slot_template.is_empty() {
            continue;
        }
        push_to(
            &mut slot_items_by_set,
            slot_set,
            SlotItem { id: str_(&row, "id").to_string(), slot_template: slot_template.to_string(), slot_type: str_(&row, "slot_type").to_string() },
        );
    }
    let mut slot_set_types: HashMap<String, String> = HashMap::new();
    for row in rows_of(tables, "slot_sets_tables") {
        let key = str_(&row, "key");
        if !key.is_empty() {
            let ty = str_(&row, "type");
            slot_set_types.insert(key.to_string(), if ty.is_empty() { key.to_string() } else { ty.to_string() });
        }
    }
    let mut foreign_slot_templates_by_type: JsRecord<Vec<ForeignSlotTemplate>> = JsRecord::new();
    let mut seen_foreign: HashMap<String, HashSet<(String, String)>> = HashMap::new();
    for (slot_set, items) in slot_items_by_set.iter() {
        let ty = slot_set_types.get(slot_set).filter(|t| !t.is_empty()).cloned().unwrap_or_else(|| slot_set.clone());
        let seen = seen_foreign.entry(ty.clone()).or_default();
        let bucket = foreign_slot_templates_by_type.get_or_insert_with(&ty, Vec::new);
        for item in items {
            if !seen.insert((item.slot_template.clone(), item.slot_type.clone())) {
                continue;
            }
            bucket.push(ForeignSlotTemplate {
                type_: ty.clone(),
                slot_set: slot_set.clone(),
                slot_template: item.slot_template.clone(),
                slot_type: item.slot_type.clone(),
                id: item.id.clone(),
            });
        }
    }

    // Horde slots belong to a military force type.
    let mut horde_slot_templates: Vec<HordeSlotTemplate> = Vec::new();
    let mut seen_horde: HashSet<(String, String)> = HashSet::new();
    for row in rows_of(tables, "military_force_type_horde_details_tables") {
        let force_type = str_(&row, "force_type");
        if force_type.is_empty() {
            continue;
        }
        for (template_column, type_column) in [("primary_slot_template", "primary_slot_type"), ("secondary_slot_template", "secondary_slot_type")] {
            let slot_template = str_(&row, template_column);
            if slot_template.is_empty() {
                continue;
            }
            let slot_type = str_(&row, type_column);
            if !seen_horde.insert((slot_template.to_string(), slot_type.to_string())) {
                continue;
            }
            horde_slot_templates.push(HordeSlotTemplate {
                force_type: force_type.to_string(),
                slot_template: slot_template.to_string(),
                slot_type: slot_type.to_string(),
                id: format!("{force_type}|{template_column}"),
            });
        }
    }

    let mut foreign_region_slot_templates: JsRecord<Vec<RegionSlot>> = JsRecord::new();
    for row in rows_of(tables, "start_pos_region_foreign_slots_tables") {
        let (campaign, region, faction, slot_set) = (str_(&row, "campaign"), str_(&row, "region"), str_(&row, "faction"), str_(&row, "slot_set"));
        if campaign.is_empty() || region.is_empty() || faction.is_empty() || slot_set.is_empty() || is_ignored_campaign_type(campaign) {
            continue;
        }
        let key = format!("{campaign}|{region}|{faction}");
        for item in slot_items_by_set.get(slot_set).map(Vec::as_slice).unwrap_or(&[]) {
            push_to(
                &mut foreign_region_slot_templates,
                &key,
                RegionSlot {
                    campaign: campaign.to_string(),
                    region: region.to_string(),
                    slot_template: item.slot_template.clone(),
                    slot_type: item.slot_type.clone(),
                    id: item.id.clone(),
                    is_foreign_slot: Some(true),
                    slot_set: Some(slot_set.to_string()),
                },
            );
        }
    }

    // --- start pos settlements
    let mut start_pos_region_by_id: HashMap<String, (String, String)> = HashMap::new();
    for row in rows_of(tables, "start_pos_regions_tables") {
        let id = str_(&row, "id");
        let campaign = str_(&row, "campaign");
        if id.is_empty() || is_ignored_campaign_type(campaign) {
            continue;
        }
        start_pos_region_by_id.insert(id.to_string(), (campaign.to_string(), str_(&row, "region").to_string()));
    }
    let mut start_pos_settlements: JsRecord<Vec<StartPosSettlement>> = JsRecord::new();
    const SETTLEMENT_BUILDING_COLUMNS: [&str; 7] =
        ["primary_building", "building1", "building2", "building3", "building4", "building5", "port_building"];
    for row in rows_of(tables, "start_pos_settlements_tables") {
        let Some((campaign, region)) = start_pos_region_by_id.get(str_(&row, "region")) else { continue };
        if campaign.is_empty() || region.is_empty() {
            continue;
        }
        push_to(
            &mut start_pos_settlements,
            &format!("{campaign}|{region}"),
            StartPosSettlement {
                campaign: campaign.clone(),
                region: region.clone(),
                settlement_id: str_(&row, "settlement_id").to_string(),
                settlement_type: optional(str_(&row, "settlement_type")),
                buildings: SETTLEMENT_BUILDING_COLUMNS.iter().map(|c| str_(&row, c)).filter(|v| !v.is_empty()).map(str::to_string).collect(),
            },
        );
    }

    // --- DLC ownership
    let mut ownership_content_packs_by_chain: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "building_chain_ownership_content_pack_junctions_tables") {
        let (chain, pack) = (str_(&row, "building_chain"), str_(&row, "ownership_content_pack"));
        if !chain.is_empty() && !pack.is_empty() {
            let list = ownership_content_packs_by_chain.get_or_insert_with(chain, Vec::new);
            if !list.iter().any(|p| p == pack) {
                list.push(pack.to_string());
            }
        }
    }
    let mut ownership_content_packs_by_level: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "building_level_ownership_content_pack_junctions_tables") {
        let (level, pack) = (str_(&row, "building_level"), str_(&row, "ownership_content_pack"));
        if !level.is_empty() && !pack.is_empty() {
            let list = ownership_content_packs_by_level.get_or_insert_with(level, Vec::new);
            if !list.iter().any(|p| p == pack) {
                list.push(pack.to_string());
            }
        }
    }

    // --- availability
    let mut availability_sets_by_chain: JsRecord<Vec<String>> = JsRecord::new();
    for row in rows_of(tables, "building_chain_availability_sets_tables") {
        let (chain, set_id) = (str_(&row, "building_chain"), str_(&row, "id"));
        if !chain.is_empty() && !set_id.is_empty() {
            push_to(&mut availability_sets_by_chain, chain, set_id.to_string());
        }
    }
    for chain in chains.keys() {
        for (prefix, set_id) in AVAILABILITY_SET_BY_CHAIN_PREFIX {
            if !chain.starts_with(prefix) {
                continue;
            }
            let set_ids = availability_sets_by_chain.get_or_insert_with(chain, Vec::new);
            if !set_ids.iter().any(|s| s == set_id) {
                set_ids.push(set_id.to_string());
            }
        }
    }
    if chains.contains_key(ROGUE_PORT_BUILDING_CHAIN) {
        let set_ids = availability_sets_by_chain.get_or_insert_with(ROGUE_PORT_BUILDING_CHAIN, Vec::new);
        if !set_ids.iter().any(|s| s == ROGUE_BUILDING_AVAILABILITY_SET) {
            set_ids.push(ROGUE_BUILDING_AVAILABILITY_SET.to_string());
        }
    }
    let mut availabilities_by_set_id: JsRecord<Vec<AvailabilityRow>> = JsRecord::new();
    for row in rows_of(tables, "building_chain_availabilities_tables") {
        let set_id = str_(&row, "set_id");
        let campaign = str_(&row, "campaign");
        if set_id.is_empty() || is_ignored_campaign_type(campaign) {
            continue;
        }
        push_to(
            &mut availabilities_by_set_id,
            set_id,
            AvailabilityRow {
                id: str_(&row, "id").to_string(),
                set_id: set_id.to_string(),
                culture: str_(&row, "culture").to_string(),
                sub_culture: str_(&row, "sub_culture").to_string(),
                faction: str_(&row, "faction").to_string(),
                campaign: campaign.to_string(),
            },
        );
    }

    // --- settlement types
    let mut settlement_type_bindings: JsRecord<Vec<SettlementTypeBinding>> = JsRecord::new();
    for row in rows_of(tables, "settlement_type_to_building_chains_junctions_tables") {
        let (chain, settlement_type) = (str_(&row, "building_chain"), str_(&row, "settlement_type"));
        if chain.is_empty() || settlement_type.is_empty() {
            continue;
        }
        push_to(
            &mut settlement_type_bindings,
            chain,
            SettlementTypeBinding { chain: chain.to_string(), settlement_type: settlement_type.to_string(), exclude: boolean(&row, "exclude", false) },
        );
    }

    let mut slot_unlocks: JsRecord<Vec<CampaignBuildingChainSlotUnlock>> = JsRecord::new();
    for row in rows_of(tables, "campaign_building_chain_slot_unlocks_tables") {
        let building_chain = str_(&row, "building_chain");
        let number = |column: &str| row.get(column).and_then(js_number).unwrap_or(f64::NAN);
        let (level, active) = (number("level"), number("active_slot_count"));
        if building_chain.is_empty() || !is_safe_integer(level) || !is_safe_integer(active) || active < 0.0 {
            continue;
        }
        push_to(
            &mut slot_unlocks,
            building_chain,
            CampaignBuildingChainSlotUnlock { building_chain: building_chain.to_string(), level: Num(level), active_slot_count: Num(active) },
        );
    }
    for rows in slot_unlocks.values_mut() {
        rows.sort_by(|a, b| diff(a.level.0, b.level.0));
    }

    // --- settlement climates
    let mut campaign_map_settlement_climates: JsRecord<String> = JsRecord::new();
    for row in rows_of(tables, "campaign_map_settlements_tables") {
        let (settlement_id, climate_type) = (str_(&row, "settlement_id"), str_(&row, "climate_type"));
        if !settlement_id.is_empty() && !climate_type.is_empty() {
            campaign_map_settlement_climates.insert(settlement_id, climate_type.to_string());
        }
    }
    let mut climate_names: HashMap<String, String> = HashMap::new();
    for row in rows_of(tables, "settlement_climate_types_tables") {
        let key = str_(&row, "type");
        if key.is_empty() {
            continue;
        }
        climate_names.insert(key.to_string(), localize(get, &format!("settlement_climate_types_ui_name_{key}")).unwrap_or_else(|| key.to_string()));
    }
    let mut climate_keys = OrderedSet::default();
    for value in campaign_map_settlement_climates.values() {
        climate_keys.insert(value);
    }
    let mut climates: Vec<BuildingsOption> = climate_keys
        .iter()
        .map(|key| BuildingsOption {
            key: key.clone(),
            localized_name: climate_names.get(key).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| key.clone()),
        })
        .collect();
    climates.sort_by(|a, b| by_name_then_key((&a.localized_name, &a.key), (&b.localized_name, &b.key)));

    // --- provinces
    let mut region_provinces: JsRecord<RegionProvince> = JsRecord::new();
    for row in rows_of(tables, "region_to_province_junctions_tables") {
        let (region, province) = (str_(&row, "region"), str_(&row, "province"));
        if !region.is_empty() && !province.is_empty() {
            region_provinces.insert(region, RegionProvince { province: province.to_string(), is_capital: str_(&row, "is_capital") == "true" });
        }
    }
    let mut provinces: Vec<BuildingsOption> = rows_of(tables, "provinces_tables")
        .iter()
        .map(|row| str_(row, "key"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsOption {
            key: key.to_string(),
            localized_name: localize(get, &format!("provinces_onscreen_{key}")).unwrap_or_else(|| key.to_string()),
        })
        .collect();
    provinces.sort_by(|a, b| by_name_then_key((&a.localized_name, &a.key), (&b.localized_name, &b.key)));

    // --- upgrades
    let upgrades: Vec<Upgrade> = rows_of(tables, "building_upgrades_junction_tables")
        .iter()
        .map(|row| Upgrade { from: str_(row, "from").to_string(), to: str_(row, "to").to_string() })
        .filter(|edge| !edge.from.is_empty() && !edge.to.is_empty() && edge.from != edge.to)
        .collect();

    // --- effects
    let mut effect_icons: HashMap<String, Option<String>> = HashMap::new();
    let effects_rows = rows_of(tables, "effects_tables");
    for row in &effects_rows {
        let effect = str_(row, "effect");
        if !effect.is_empty() {
            effect_icons.insert(effect.to_string(), optional(str_(row, "icon")));
        }
    }
    let mut effect_meta: JsRecord<EffectMeta> = JsRecord::new();
    let mut effect_scope_counts: HashMap<String, Vec<(String, u64)>> = HashMap::new();
    let mut effects_by_level: JsRecord<Vec<BuildingEffectRow>> = JsRecord::new();
    let junction_rows = rows_of(tables, "building_effects_junction_tables");
    for row in &junction_rows {
        let building = str_(row, "building");
        let effect_key = str_(row, "effect");
        if building.is_empty() || effect_key.is_empty() {
            continue;
        }
        let icon = effect_icons.get(effect_key).cloned().flatten();
        if !effect_meta.contains_key(effect_key) {
            let description = get_raw_effect_localization(effect_key, get, false);
            effect_meta.insert(
                effect_key,
                EffectMeta { icon: icon.clone(), description: (description != effect_key).then_some(description) },
            );
        }
        let value = num(row, "value");
        let scope = str_(row, "effect_scope");
        if !scope.is_empty() {
            let counts = effect_scope_counts.entry(effect_key.to_string()).or_default();
            match counts.iter_mut().find(|(s, _)| s == scope) {
                Some((_, n)) => *n += 1,
                None => counts.push((scope.to_string(), 1)),
            }
        }
        push_to(
            &mut effects_by_level,
            building,
            BuildingEffectRow {
                building: building.to_string(),
                effect_key: effect_key.to_string(),
                scope: scope.to_string(),
                value: Num(value),
                localized_key: format_effect_localization(effect_key, Some(&number_to_string(value)), get, false),
                icon,
            },
        );
    }

    // --- units
    let mut land_unit_by_main_unit: HashMap<String, String> = HashMap::new();
    let main_units_rows = rows_of(tables, "main_units_tables");
    for row in &main_units_rows {
        let (unit, land_unit) = (str_(row, "unit"), str_(row, "land_unit"));
        if !unit.is_empty() && !land_unit.is_empty() {
            land_unit_by_main_unit.insert(unit.to_string(), land_unit.to_string());
        }
    }
    let unit_name = |unit_key: &str| -> String {
        let from_land = land_unit_by_main_unit.get(unit_key).and_then(|land| localize(get, &format!("land_units_onscreen_name_{land}")));
        from_land
            .or_else(|| localize(get, &format!("land_units_onscreen_name_{unit_key}")))
            .unwrap_or_else(|| unit_key.to_string())
    };
    let mut card_name_by_land_unit: HashMap<String, String> = HashMap::new();
    for row in rows_of(tables, "unit_variants_tables") {
        let (land_unit, card) = (str_(&row, "unit"), str_(&row, "unit_card"));
        if land_unit.is_empty() || card.is_empty() {
            continue;
        }
        if str_(&row, "faction").is_empty() || !card_name_by_land_unit.get(land_unit).is_some_and(|c| !c.is_empty()) {
            card_name_by_land_unit.insert(land_unit.to_string(), card.to_string());
        }
    }
    let unit_card_path = |unit_key: &str| -> String {
        let by_land = land_unit_by_main_unit.get(unit_key).and_then(|land| card_name_by_land_unit.get(land)).filter(|c| !c.is_empty());
        let card = by_land
            .or_else(|| card_name_by_land_unit.get(unit_key).filter(|c| !c.is_empty()))
            .map(String::as_str)
            .unwrap_or(unit_key);
        lower(&format!("ui\\units\\icons\\{card}.png"))
    };

    let mut units_by_group: JsRecord<Vec<(String, f64)>> = JsRecord::new();
    for row in rows_of(tables, "armed_citizenry_units_to_unit_groups_junctions_tables") {
        let (unit_group, unit) = (str_(&row, "unit_group"), str_(&row, "unit"));
        if unit_group.is_empty() || unit.is_empty() {
            continue;
        }
        push_to(&mut units_by_group, unit_group, (unit.to_string(), num(&row, "priority")));
    }
    for units in units_by_group.values_mut() {
        units.sort_by(|a, b| diff(a.1, b.1));
    }
    let mut garrison_units_by_group: JsRecord<Vec<BuildingUnitRow>> = JsRecord::new();
    for (unit_group, units) in units_by_group.iter() {
        garrison_units_by_group.insert(
            unit_group,
            units
                .iter()
                .map(|(unit, priority)| BuildingUnitRow {
                    unit_key: unit.clone(),
                    localized_name: unit_name(unit),
                    card_path: Some(unit_card_path(unit)),
                    faction: None,
                    xp: None,
                    unit_group: Some(unit_group.clone()),
                    priority: Some(Num(*priority)),
                })
                .collect(),
        );
    }
    let mut garrison_by_level: JsRecord<Vec<BuildingUnitRow>> = JsRecord::new();
    let mut seen_garrison: HashMap<String, HashSet<(String, String)>> = HashMap::new();
    for row in rows_of(tables, "building_level_armed_citizenry_junctions_tables") {
        let (building, unit_group) = (str_(&row, "building_level"), str_(&row, "unit_group"));
        if building.is_empty() || unit_group.is_empty() {
            continue;
        }
        let seen = seen_garrison.entry(building.to_string()).or_default();
        let bucket = garrison_by_level.get_or_insert_with(building, Vec::new);
        for unit in garrison_units_by_group.get(unit_group).map(Vec::as_slice).unwrap_or(&[]) {
            if !seen.insert((unit.unit_key.clone(), unit_group.to_string())) {
                continue;
            }
            bucket.push(unit.clone());
        }
    }
    let mut recruitable_by_level: JsRecord<Vec<BuildingUnitRow>> = JsRecord::new();
    for row in rows_of(tables, "building_units_allowed_tables") {
        let (building, unit) = (str_(&row, "building"), str_(&row, "unit"));
        if building.is_empty() || unit.is_empty() {
            continue;
        }
        push_to(
            &mut recruitable_by_level,
            building,
            BuildingUnitRow {
                unit_key: unit.to_string(),
                localized_name: unit_name(unit),
                card_path: Some(unit_card_path(unit)),
                faction: optional(str_(&row, "faction")),
                xp: Some(Num(num(&row, "XP"))),
                unit_group: None,
                priority: None,
            },
        );
    }

    // --- dropdown options
    let mut campaign_keys = OrderedSet::default();
    for row in rows_of(tables, "campaigns_tables") {
        let key = str_(&row, "campaign_name");
        if !key.is_empty() && !is_ignored_campaign_type(key) {
            campaign_keys.insert(key);
        }
    }
    for slots in region_slot_templates.values() {
        for slot in slots {
            if !slot.campaign.is_empty() {
                campaign_keys.insert(&slot.campaign);
            }
        }
    }
    let mut campaigns: Vec<BuildingsOption> = campaign_keys
        .iter()
        .map(|key| BuildingsOption {
            key: key.clone(),
            localized_name: localize(get, &format!("campaigns_onscreen_name_{key}")).unwrap_or_else(|| key.clone()),
        })
        .collect();
    campaigns.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let mut campaigns_by_region: HashMap<String, OrderedSet> = HashMap::new();
    for slots in region_slot_templates.values() {
        for slot in slots {
            campaigns_by_region.entry(slot.region.clone()).or_default().insert(&slot.campaign);
        }
    }
    let mut regions: Vec<BuildingsRegionOption> = rows_of(tables, "regions_tables")
        .iter()
        .map(|row| str_(row, "key"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsRegionOption {
            key: key.to_string(),
            localized_name: localize(get, &format!("regions_onscreen_{key}")).unwrap_or_else(|| key.to_string()),
            campaigns: campaigns_by_region.get(key).map(|s| s.iter().cloned().collect()).unwrap_or_default(),
        })
        .collect();
    regions.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    let mut cultures: Vec<BuildingsOption> = rows_of(tables, "cultures_tables")
        .iter()
        .map(|row| str_(row, "key"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsOption {
            key: key.to_string(),
            localized_name: localize(get, &format!("cultures_name_{key}")).unwrap_or_else(|| key.to_string()),
        })
        .collect();
    cultures.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let mut subcultures: Vec<BuildingsSubcultureOption> = rows_of(tables, "cultures_subcultures_tables")
        .iter()
        .map(|row| (str_(row, "subculture"), str_(row, "culture")))
        .filter(|(key, _)| !key.is_empty())
        .map(|(key, culture)| BuildingsSubcultureOption {
            key: key.to_string(),
            culture: culture.to_string(),
            localized_name: localize(get, &format!("cultures_subcultures_name_{key}")).unwrap_or_else(|| key.to_string()),
        })
        .collect();
    subcultures.sort_by(|a, b| collation::compare(&a.key, &b.key));
    let culture_by_subculture: HashMap<&str, &str> = subcultures.iter().map(|s| (s.key.as_str(), s.culture.as_str())).collect();

    let mut factions: Vec<BuildingsFactionOption> = rows_of(tables, "factions_tables")
        .iter()
        .filter(|row| !str_(row, "key").is_empty())
        .map(|row| {
            let key = str_(row, "key");
            let subculture = str_(row, "subculture");
            BuildingsFactionOption {
                key: key.to_string(),
                subculture: subculture.to_string(),
                military_group: str_(row, "military_group").to_string(),
                is_quest_faction: boolean(row, "is_quest_faction", false),
                is_rebel: boolean(row, "is_rebel", false),
                flag_path: optional(str_(row, "flags_path")),
                culture: culture_by_subculture.get(subculture).copied().unwrap_or("").to_string(),
                localized_name: localize(get, &format!("factions_screen_name_{key}")).unwrap_or_else(|| key.to_string()),
            }
        })
        .collect();
    factions.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    let mut settlement_types: Vec<BuildingsOption> = rows_of(tables, "settlement_types_tables")
        .iter()
        .map(|row| str_(row, "key"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsOption {
            key: key.to_string(),
            localized_name: localize(get, &format!("settlement_types_name_{key}")).unwrap_or_else(|| key.to_string()),
        })
        .collect();
    settlement_types.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let mut units: Vec<BuildingsOption> = main_units_rows
        .iter()
        .map(|row| str_(row, "unit"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsOption { key: key.to_string(), localized_name: unit_name(key) })
        .collect();
    units.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    let mut unit_groups: Vec<BuildingsOption> = rows_of(tables, "armed_citizenry_unit_groups_tables")
        .iter()
        .map(|row| str_(row, "unit_group"))
        .filter(|k| !k.is_empty())
        .map(|key| BuildingsOption { key: key.to_string(), localized_name: key.to_string() })
        .collect();
    unit_groups.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let mut effects: Vec<BuildingsEffectOption> = effects_rows
        .iter()
        .map(|row| str_(row, "effect"))
        .filter(|k| !k.is_empty())
        .map(|key| {
            let meta = effect_meta.get(key);
            BuildingsEffectOption {
                key: key.to_string(),
                localized_name: meta.and_then(|m| m.description.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| key.to_string()),
                used_by_buildings: meta.is_some(),
                preferred_scope: effect_scope_counts.get(key).and_then(|counts| {
                    counts
                        .iter()
                        .min_by(|(a_scope, a_count), (b_scope, b_count)| b_count.cmp(a_count).then_with(|| collation::compare(a_scope, b_scope)))
                        .map(|(scope, _)| scope.clone())
                }),
            }
        })
        .collect();
    effects.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    let mut effect_scope_set = OrderedSet::default();
    for row in &junction_rows {
        let scope = str_(row, "effect_scope");
        if !scope.is_empty() {
            effect_scope_set.insert(scope);
        }
    }
    let mut effect_scopes: Vec<String> = effect_scope_set.iter().cloned().collect();
    effect_scopes.sort_by(|a, b| cmp_utf16(a, b));

    // --- CAI
    let mut cai_values_by_chain: JsRecord<Vec<JsRecord<String>>> = JsRecord::new();
    for row in rows_of(tables, "cai_construction_system_building_values_tables") {
        let chain = str_(&row, "building_chain");
        if !chain.is_empty() {
            push_to(&mut cai_values_by_chain, chain, row_record(&row));
        }
    }
    let mut cai_synergies_by_chain: JsRecord<Vec<JsRecord<String>>> = JsRecord::new();
    for row in rows_of(tables, "cai_construction_system_synergies_tables") {
        // A synergy names two chains and is filed under each; the copies are never the row itself, so a row naming
        // the same chain twice is filed twice (`bucket.includes(row)` is never true in the TypeScript).
        for column in ["existing_building_chain_key", "potential_buiding_chain_key"] {
            let chain = str_(&row, column);
            if !chain.is_empty() {
                push_to(&mut cai_synergies_by_chain, chain, row_record(&row));
            }
        }
    }

    // --- numeric id cursors
    let mut next_numeric_ids: JsRecord<Num> = JsRecord::new();
    for (table, column) in NUMERIC_ID_COLUMNS {
        let mut highest = -1.0_f64;
        for chunk in &tables[table_pos(table)] {
            let Some(at) = chunk.cols.iter().position(|c| c == column) else {
                // an absent column reads `Number(undefined)`, NaN: no row counts
                continue;
            };
            for cell in &chunk.data[at] {
                if let Some(parsed) = js_number(cell).filter(|p| p.is_finite()) {
                    if parsed > highest {
                        highest = parsed;
                    }
                }
            }
        }
        next_numeric_ids.insert(table, Num(highest + 1.0));
    }

    BuiltBuildingsData {
        super_chains,
        chains,
        levels_by_key,
        level_keys_by_chain,
        variants_by_level,
        instances,
        sets,
        set_bindings,
        chain_set_parents,
        chain_set_items,
        permitted_by_template,
        super_chains_by_template,
        region_slot_templates,
        foreign_region_slot_templates,
        foreign_slot_templates_by_type,
        horde_slot_templates,
        start_pos_settlements,
        campaign_map_settlement_climates,
        availability_sets_by_chain,
        availabilities_by_set_id,
        settlement_type_bindings,
        ownership_content_packs_by_chain,
        ownership_content_packs_by_level,
        campaign_building_chain_slot_unlocks_by_chain: slot_unlocks,
        upgrades,
        effects_by_level,
        garrison_units_by_group,
        garrison_by_level,
        recruitable_by_level,
        variant_loc,
        campaigns,
        regions,
        cultures,
        subcultures,
        factions,
        settlement_types,
        climates,
        region_provinces,
        provinces,
        units,
        unit_groups,
        effects,
        effect_scopes,
        effect_meta,
        cai_values_by_chain,
        cai_synergies_by_chain,
        next_numeric_ids,
        building_frame: None,
        clone_source_pack_paths: None,
    }
}
