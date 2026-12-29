//! Which buildings a region offers, for one set of filters (`src/buildingsData/derive.ts`). Pure functions over
//! [`BuiltBuildingsData`]; the icon URLs and clone source pack paths are filled in afterwards by [`super::view`]
//! (`decorateBuildingsView`). The game's real rules are not published; the two permissive guesses of the TypeScript are
//! kept as they are.
use super::assemble::HIDDEN_BUILDING_CHAIN_PREFIX;
use super::extract::variant_loc_key;
use super::types::*;
use super::{JsRecord, Num};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use whmm_core::collation;
use whmm_core::js::cmp_utf16;

/// Bucket for levels no building set claims, rendered last.
pub const NO_SET_KEY: &str = "__no_set__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BuildingsBoardMode {
    Normal,
    Undercity,
    Horde,
}

/// `BuildingsRegionQuery`. Absent options are `undefined`; an empty string is falsy where the TypeScript tests truth.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsRegionQuery {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mode: Option<BuildingsBoardMode>,
    #[serde(default)]
    pub campaign: String,
    #[serde(default)]
    pub region: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub foreign_slot_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub settlement_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub culture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub subculture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub faction: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub primary_building: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_hidden_in_ui: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_hidden_sets: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_levels_without_variant: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_ruin_levels: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_unbanded_levels: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_other_culture_chains: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub include_chains_without_availability: Option<bool>,
}

fn truthy(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

impl BuildingsRegionQuery {
    /// `boardModeOf`: `mode` is authoritative; a query that only names a foreign slot type browses `undercity`.
    pub fn board_mode(&self) -> BuildingsBoardMode {
        self.mode.unwrap_or(if truthy(&self.foreign_slot_type).is_some() { BuildingsBoardMode::Undercity } else { BuildingsBoardMode::Normal })
    }
    fn culture(&self) -> Option<&str> {
        truthy(&self.culture)
    }
    fn subculture(&self) -> Option<&str> {
        truthy(&self.subculture)
    }
    fn faction(&self) -> Option<&str> {
        truthy(&self.faction)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// View types

row_view! {
    /// `BuildingEffectRow` as a tile carries it, with the icon URL main-side `decorateBuildingsView` sets.
    pub struct TileEffect {
        pub building: String,
        pub effect_key: String,
        pub scope: String,
        pub value: Num,
        pub localized_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon_url: Opt,
    }
}

row_view! {
    pub struct TileUnit {
        pub unit_key: String,
        pub localized_name: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub card_path: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub card_url: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub faction: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub xp: Option<Num>,
        #[serde(skip_serializing_if = "Option::is_none")] pub unit_group: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub priority: Option<Num>,
    }
}

impl From<&BuildingEffectRow> for TileEffect {
    fn from(e: &BuildingEffectRow) -> Self {
        TileEffect {
            building: e.building.clone(),
            effect_key: e.effect_key.clone(),
            scope: e.scope.clone(),
            value: e.value,
            localized_key: e.localized_key.clone(),
            icon: e.icon.clone(),
            icon_url: None,
        }
    }
}

impl From<&BuildingUnitRow> for TileUnit {
    fn from(u: &BuildingUnitRow) -> Self {
        TileUnit {
            unit_key: u.unit_key.clone(),
            localized_name: u.localized_name.clone(),
            card_path: u.card_path.clone(),
            card_url: None,
            faction: u.faction.clone(),
            xp: u.xp,
            unit_group: u.unit_group.clone(),
            priority: u.priority,
        }
    }
}

row_view! {
    pub struct BuildingsTile {
        pub level_key: String,
        pub chain_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub super_chain_key: Opt,
        pub set_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub clone_source_pack_path: Opt,
        pub level: Num,
        pub tier_row: Num,
        pub roman_numeral: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub level_row_values: Option<Arc<JsRecord<String>>>,
        pub create_time: Num,
        pub create_cost: Num,
        pub upkeep_cost: Num,
        pub food_cost: Num,
        pub development_point_cost: Num,
        pub only_in_capital: bool,
        pub faction_unique: bool,
        pub visible_in_ui: bool,
        #[serde(skip_serializing_if = "Option::is_none")] pub instance_key: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub instance_limit: Option<Num>,
        pub title: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub short_description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub long_description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon_url: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon_path: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub variant: Option<BuildingVariantRow>,
        pub variant_count: Num,
        #[serde(skip_serializing_if = "Option::is_none")] pub ownership_content_packs: Option<Vec<String>>,
        pub effects: Vec<TileEffect>,
        pub garrison: Vec<TileUnit>,
        pub recruitable: Vec<TileUnit>,
        #[serde(skip_serializing_if = "Option::is_none")] pub recruitable_rows: Option<Vec<TileUnit>>,
        pub is_existing_in_region: bool,
        pub has_no_variant: bool,
        pub is_ruin: bool,
        pub is_settlement_or_port: bool,
        pub is_duplicated_across_sets: bool,
        pub is_foreign_slot: bool,
        #[serde(skip_serializing_if = "Option::is_none")] pub slot_types: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")] pub slot_templates: Option<Vec<String>>,
    }
}

row_view! {
    pub struct BuildingsChainColumn {
        pub chain_key: String,
        pub localized_name: String,
        pub sort_order: Num,
        pub tiles: Vec<BuildingsTile>,
        pub sources: Vec<String>,
    }
}

row_view! {
    pub struct BuildingsSetBand {
        pub set_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub clone_source_pack_path: Opt,
        pub localized_name: String,
        pub colour_r: Num,
        pub colour_g: Num,
        pub colour_b: Num,
        pub sort_order: Num,
        pub show_in_ui: bool,
        pub columns: Vec<BuildingsChainColumn>,
    }
}

row_view! {
    pub struct BuildingsUpgradeEdge {
        pub from_level_key: String,
        pub to_level_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub raw: Option<Upgrade>,
        pub is_implicit: bool,
    }
}

row_view! {
    pub struct DisabledLevel {
        pub level_key: String,
        pub variant: BuildingVariantRow,
    }
}

row_view! {
    pub struct BuildingsRegionView {
        pub query: BuildingsRegionQuery,
        #[serde(skip_serializing_if = "Option::is_none")] pub building_frame_url: Opt,
        pub bands: Vec<BuildingsSetBand>,
        pub edges: Vec<BuildingsUpgradeEdge>,
        pub cultures_without_chains: Vec<String>,
        pub settlement_type_options: Vec<BuildingsOption>,
        pub settlement_type_disabled: bool,
        pub disabled_levels: Vec<DisabledLevel>,
        pub existing_buildings: Vec<String>,
        pub slot_templates: Vec<RegionSlot>,
        #[serde(skip_serializing_if = "Option::is_none")] pub max_slot_count: Option<Num>,
    }
}

row_view! {
    pub struct BuildingsForeignSlotTypeOption {
        pub key: String,
        pub localized_name: String,
        pub slot_templates: Vec<String>,
        pub cultures: Vec<String>,
        pub subcultures: Vec<String>,
        pub factions: Vec<String>,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// JS helpers

/// A JS `Set<string>`: insertion order, a deleted entry that is added again goes to the end.
#[derive(Debug, Clone, Default)]
struct JsSet {
    index: HashMap<String, usize>,
    items: Vec<Option<String>>,
}

impl JsSet {
    fn add(&mut self, value: &str) {
        if !self.index.contains_key(value) {
            self.index.insert(value.to_string(), self.items.len());
            self.items.push(Some(value.to_string()));
        }
    }
    fn delete(&mut self, value: &str) {
        if let Some(i) = self.index.remove(value) {
            self.items[i] = None;
        }
    }
    fn has(&self, value: &str) -> bool {
        self.index.contains_key(value)
    }
    fn iter(&self) -> impl Iterator<Item = &String> + '_ {
        self.items.iter().flatten()
    }
}

/// `Math.max(0, x)`: NaN stays NaN.
fn max0(x: f64) -> f64 {
    if x.is_nan() {
        x
    } else {
        x.max(0.0)
    }
}

/// `a - b || tiebreak` as a comparator: a NaN or zero difference falls through to the tiebreak.
fn by_difference(a: f64, b: f64) -> std::cmp::Ordering {
    let d = a - b;
    if d > 0.0 {
        std::cmp::Ordering::Greater
    } else if d < 0.0 {
        std::cmp::Ordering::Less
    } else {
        std::cmp::Ordering::Equal
    }
}

const ROMAN_NUMERALS: [(u64, &str); 13] = [
    (1000, "M"),
    (900, "CM"),
    (500, "D"),
    (400, "CD"),
    (100, "C"),
    (90, "XC"),
    (50, "L"),
    (40, "XL"),
    (10, "X"),
    (9, "IX"),
    (5, "V"),
    (4, "IV"),
    (1, "I"),
];

/// `toRoman`: levels are numbered from 0 in the DB but shown as I upwards, so callers pass `level + 1`.
pub fn to_roman(value: f64) -> String {
    if !value.is_finite() || value < 1.0 {
        return String::new();
    }
    let mut remaining = value.floor() as u64;
    let mut out = String::new();
    for (amount, numeral) in ROMAN_NUMERALS {
        while remaining >= amount {
            out.push_str(numeral);
            remaining -= amount;
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Chain sets, availability, variants, sets

/// `expandChainSet`: every chain a chain set resolves to, following `parent_set` upwards (the child's `remove` rows win).
fn expand_chain_set(data: &BuiltBuildingsData, set_key: &str, seen: &mut HashSet<String>) -> JsSet {
    if !seen.insert(set_key.to_string()) {
        return JsSet::default();
    }
    let parent = data.chain_set_parents.get(set_key).and_then(|p| p.as_deref()).filter(|p| !p.is_empty());
    let mut chains = match parent {
        Some(parent) => expand_chain_set(data, parent, seen),
        None => JsSet::default(),
    };
    for item in data.chain_set_items.get(set_key).map_or(&[][..], Vec::as_slice) {
        let item_chains: Vec<&str> = if let Some(chain) = item.chain.as_deref() {
            vec![chain]
        } else if let Some(super_chain) = item.super_chain.as_deref() {
            data.super_chains.get(super_chain).map_or_else(Vec::new, |c| c.iter().map(String::as_str).collect())
        } else {
            Vec::new()
        };
        for chain in item_chains {
            if item.remove {
                chains.delete(chain);
            } else {
                chains.add(chain);
            }
        }
    }
    chains
}

/// `culture -> subculture/faction` lookups of one data set.
struct Lookups<'a> {
    culture_by_subculture: HashMap<&'a str, &'a str>,
    culture_by_faction: HashMap<&'a str, &'a str>,
}

impl<'a> Lookups<'a> {
    fn new(data: &'a BuiltBuildingsData) -> Self {
        Lookups {
            culture_by_subculture: data.subcultures.iter().map(|s| (s.key.as_str(), s.culture.as_str())).collect(),
            culture_by_faction: data.factions.iter().map(|f| (f.key.as_str(), f.culture.as_str())).collect(),
        }
    }
    fn culture_of_subculture(&self, subculture: &str) -> Option<&str> {
        self.culture_by_subculture.get(subculture).copied()
    }
    fn culture_of_faction(&self, faction: &str) -> Option<&str> {
        self.culture_by_faction.get(faction).copied()
    }
}

/// `availabilityMatches`: a column the row leaves empty is unconstrained, a column the query leaves undefined too,
/// except that a subculture or faction the row names still has to belong to the culture the query names.
fn availability_matches(row: &AvailabilityRow, query: &BuildingsRegionQuery, lookups: &Lookups<'_>) -> bool {
    if !row.campaign.is_empty() && row.campaign != query.campaign {
        return false;
    }
    if !row.culture.is_empty() {
        if let Some(culture) = query.culture() {
            if row.culture != culture {
                return false;
            }
        }
    }
    if !row.sub_culture.is_empty() {
        if let Some(subculture) = query.subculture() {
            if row.sub_culture != subculture {
                return false;
            }
        } else if let Some(culture) = query.culture() {
            if lookups.culture_of_subculture(&row.sub_culture) != Some(culture) {
                return false;
            }
        }
    }
    if !row.faction.is_empty() {
        if let Some(faction) = query.faction() {
            if row.faction != faction {
                return false;
            }
        } else if let Some(culture) = query.culture() {
            if lookups.culture_of_faction(&row.faction) != Some(culture) {
                return false;
            }
        }
    }
    true
}

/// Whether the culture, subculture and faction a variant names let the query in.
fn variant_matches(variant: &BuildingVariantRow, query: &BuildingsRegionQuery, lookups: &Lookups<'_>) -> bool {
    if !variant.culture.is_empty() {
        if let Some(culture) = query.culture() {
            if variant.culture != culture {
                return false;
            }
        }
    }
    if !variant.subculture.is_empty() {
        if let Some(subculture) = query.subculture() {
            if variant.subculture != subculture {
                return false;
            }
        } else if let Some(culture) = query.culture() {
            if lookups.culture_of_subculture(&variant.subculture) != Some(culture) {
                return false;
            }
        }
    }
    if !variant.faction.is_empty() {
        if let Some(faction) = query.faction() {
            if variant.faction != faction {
                return false;
            }
        } else if let Some(culture) = query.culture() {
            if lookups.culture_of_faction(&variant.faction) != Some(culture) {
                return false;
            }
        }
    }
    true
}

struct PickedVariant<'a> {
    variant: Option<&'a BuildingVariantRow>,
    disabled_by: Option<&'a BuildingVariantRow>,
    candidate_count: usize,
}

/// `pickCultureVariant`: the most specific candidate that does not disable (ties go to the later one), or the variant
/// that disables the building when every column it pins was pinned to the same value by the query.
fn pick_culture_variant<'a>(
    data: &'a BuiltBuildingsData,
    level_key: &str,
    query: &BuildingsRegionQuery,
    lookups: &Lookups<'_>,
) -> PickedVariant<'a> {
    let candidates: Vec<&BuildingVariantRow> =
        data.variants_by_level.get(level_key).map_or(&[][..], Vec::as_slice).iter().filter(|v| variant_matches(v, query, lookups)).collect();

    // Every column this row pins was pinned to the same value by the query.
    let applies_exactly = |variant: &BuildingVariantRow| {
        (variant.culture.is_empty() || Some(variant.culture.as_str()) == query.culture.as_deref())
            && (variant.subculture.is_empty() || Some(variant.subculture.as_str()) == query.subculture.as_deref())
            && (variant.faction.is_empty() || Some(variant.faction.as_str()) == query.faction.as_deref())
    };
    if let Some(disabled_by) = candidates.iter().copied().find(|v| v.disables && applies_exactly(v)) {
        return PickedVariant { variant: None, disabled_by: Some(disabled_by), candidate_count: candidates.len() };
    }
    let mut best: Option<&BuildingVariantRow> = None;
    for candidate in &candidates {
        if candidate.disables {
            continue;
        }
        if best.map_or(true, |b| candidate.specificity.0 >= b.specificity.0) {
            best = Some(candidate);
        }
    }
    PickedVariant { variant: best, disabled_by: None, candidate_count: candidates.len() }
}

/// `resolveSetsForLevel`: the chain's binding wins, a level's own binding is used only when its chain has none; an
/// `exclude` row removes that set at either granularity.
fn resolve_sets_for_level(data: &BuiltBuildingsData, level_key: &str, chain_key: &str) -> Vec<String> {
    let mut level_sets = JsSet::default();
    let mut chain_sets = JsSet::default();
    let mut excluded: HashSet<&str> = HashSet::new();
    for binding in &data.set_bindings {
        let matches_level = binding.level.as_deref() == Some(level_key);
        let matches_chain = binding.chain.as_deref() == Some(chain_key);
        if !matches_level && !matches_chain {
            continue;
        }
        if binding.exclude {
            excluded.insert(binding.set.as_str());
        } else if matches_chain {
            chain_sets.add(&binding.set);
        } else {
            level_sets.add(&binding.set);
        }
    }
    let chosen = if chain_sets.index.is_empty() { &level_sets } else { &chain_sets };
    chosen.iter().filter(|s| !excluded.contains(s.as_str())).cloned().collect()
}

/// `isChainForAnotherCulture`: some level of the chain names a culture and none of them is this one.
fn is_chain_for_another_culture(data: &BuiltBuildingsData, chain_key: &str, culture: Option<&str>) -> bool {
    let Some(culture) = culture else { return false };
    let mut names_any_culture = false;
    for level_key in data.level_keys_by_chain.get(chain_key).map_or(&[][..], Vec::as_slice) {
        for variant in data.variants_by_level.get(level_key).map_or(&[][..], Vec::as_slice) {
            if variant.culture.is_empty() {
                continue;
            }
            if variant.culture == culture {
                return false;
            }
            names_any_culture = true;
        }
    }
    names_any_culture
}

/// `tierRowOf`.
fn tier_row_of(level: &BuildingLevelRow, is_settlement_or_port: bool) -> f64 {
    if is_settlement_or_port {
        return max0(level.level.0 - 1.0);
    }
    let requirement = level.primary_slot_level_requirement.0;
    if requirement.is_finite() {
        max0(requirement - 1.0)
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Slot templates

/// `foreignSlotTemplatesForType`: every slot template one `slot_sets_tables.type` offers, shaped like a region slot.
pub fn foreign_slot_templates_for_type(data: &BuiltBuildingsData, foreign_slot_type: &str, campaign: &str) -> Vec<RegionSlot> {
    data.foreign_slot_templates_by_type.get(foreign_slot_type).map_or_else(Vec::new, |entries| {
        entries
            .iter()
            .map(|entry| RegionSlot {
                campaign: campaign.to_string(),
                region: String::new(),
                slot_template: entry.slot_template.clone(),
                slot_type: entry.slot_type.clone(),
                id: entry.id.clone(),
                is_foreign_slot: Some(true),
                slot_set: Some(entry.slot_set.clone()),
            })
            .collect()
    })
}

/// `hordeSlotTemplatesFor`: every horde slot template, shaped like a region slot.
pub fn horde_slot_templates_for(data: &BuiltBuildingsData, campaign: &str) -> Vec<RegionSlot> {
    data.horde_slot_templates
        .iter()
        .map(|entry| RegionSlot {
            campaign: campaign.to_string(),
            region: String::new(),
            slot_template: entry.slot_template.clone(),
            slot_type: entry.slot_type.clone(),
            id: entry.id.clone(),
            is_foreign_slot: None,
            slot_set: None,
        })
        .collect()
}

#[derive(Debug, Clone)]
struct SlotTemplateChains {
    candidate_chains: JsSet,
    sources_by_chain: HashMap<String, Vec<String>>,
    /// Which slot types offered each chain, which is what marks its level 0 as a ruin.
    slot_types_by_chain: HashMap<String, HashSet<String>>,
    foreign_slot_chains: HashSet<String>,
    /// Chains a slot template names by key, rather than reaching them through a chain set or superchain.
    direct_chains: HashSet<String>,
}

/// `collectChainsForSlotTemplates`: every chain a set of slot templates permits, before availability is considered.
fn collect_chains_for_slot_templates(data: &BuiltBuildingsData, slot_templates: &[RegionSlot], allow_horde_chains: bool) -> SlotTemplateChains {
    let mut out = SlotTemplateChains {
        candidate_chains: JsSet::default(),
        sources_by_chain: HashMap::new(),
        slot_types_by_chain: HashMap::new(),
        foreign_slot_chains: HashSet::new(),
        direct_chains: HashSet::new(),
    };
    let add_chain = |out: &mut SlotTemplateChains, chain: &str, source: &str, slot_type: &str, is_foreign_slot: bool| {
        // Legacy pre-rework horde chains remain in broad vanilla chain sets but are not region buildings.
        if !allow_horde_chains && chain.starts_with(HIDDEN_BUILDING_CHAIN_PREFIX) {
            return;
        }
        if !data.chains.contains_key(chain) {
            return;
        }
        out.candidate_chains.add(chain);
        let sources = out.sources_by_chain.entry(chain.to_string()).or_default();
        if !sources.iter().any(|s| s == source) {
            sources.push(source.to_string());
        }
        out.slot_types_by_chain.entry(chain.to_string()).or_default().insert(slot_type.to_string());
        if is_foreign_slot {
            out.foreign_slot_chains.insert(chain.to_string());
        }
    };

    let mut removals: Vec<Vec<String>> = Vec::new();
    for slot in slot_templates {
        let template = slot.slot_template.as_str();
        for row in data.permitted_by_template.get(template).map_or(&[][..], Vec::as_slice) {
            let chains: Vec<String> = if let Some(chain) = row.chain.as_deref() {
                vec![chain.to_string()]
            } else if let Some(super_chain) = row.super_chain.as_deref() {
                data.super_chains.get(super_chain).cloned().unwrap_or_default()
            } else if let Some(chain_set) = row.chain_set.as_deref() {
                expand_chain_set(data, chain_set, &mut HashSet::new()).iter().cloned().collect()
            } else {
                Vec::new()
            };
            if row.remove {
                removals.push(chains);
                continue;
            }
            let via = if let Some(chain_set) = row.chain_set.as_deref() {
                format!("slot_template:{template} via chain_set:{chain_set}")
            } else if let Some(super_chain) = row.super_chain.as_deref() {
                format!("slot_template:{template} via super_chain:{super_chain}")
            } else {
                format!("slot_template:{template}")
            };
            for chain in &chains {
                add_chain(&mut out, chain, &via, &slot.slot_type, slot.is_foreign_slot == Some(true));
                if row.chain.is_some() && out.candidate_chains.has(chain) {
                    out.direct_chains.insert(chain.clone());
                }
            }
        }
        for super_chain in data.super_chains_by_template.get(template).map_or(&[][..], Vec::as_slice) {
            for chain in data.super_chains.get(super_chain).map_or(&[][..], Vec::as_slice) {
                add_chain(
                    &mut out,
                    chain,
                    &format!("slot_template:{template} via superchain junction:{super_chain}"),
                    &slot.slot_type,
                    slot.is_foreign_slot == Some(true),
                );
            }
        }
    }
    // Adds first, then removes, so a remove row is not undone by a later add.
    for chains in &removals {
        for chain in chains {
            out.candidate_chains.delete(chain);
            out.sources_by_chain.remove(chain);
            out.slot_types_by_chain.remove(chain);
            out.foreign_slot_chains.remove(chain);
            out.direct_chains.remove(chain);
        }
    }
    out
}

struct RegionChainContext {
    slot_templates: Vec<RegionSlot>,
    available_chains: Vec<String>,
    sources_by_chain: HashMap<String, Vec<String>>,
    slot_types_by_chain: HashMap<String, HashSet<String>>,
    foreign_slot_chains: HashSet<String>,
    settlement_type_options: Vec<BuildingsOption>,
    settlement_type_disabled: bool,
}

/// `resolveRegionChainContext`: slot templates, candidate chains, availability and settlement types of a region.
/// `restriction` replaces the slot templates with chains collected beforehand (the landmarks).
fn resolve_region_chain_context(
    data: &BuiltBuildingsData,
    query: &BuildingsRegionQuery,
    lookups: &Lookups<'_>,
    restriction: Option<&SlotTemplateChains>,
) -> RegionChainContext {
    use BuildingsBoardMode::*;
    let mode = query.board_mode();
    let region_key = format!("{}|{}", query.campaign, query.region);
    let region_slot_templates: Vec<RegionSlot> =
        if mode == Normal && restriction.is_none() { data.region_slot_templates.get(&region_key).cloned().unwrap_or_default() } else { Vec::new() };
    let foreign_slot_templates: Vec<RegionSlot> = match mode {
        Undercity => match truthy(&query.foreign_slot_type) {
            Some(t) => foreign_slot_templates_for_type(data, t, &query.campaign),
            None => Vec::new(),
        },
        Normal => match query.faction().filter(|_| restriction.is_none()) {
            Some(faction) => data.foreign_region_slot_templates.get(&format!("{region_key}|{faction}")).cloned().unwrap_or_default(),
            None => Vec::new(),
        },
        Horde => Vec::new(),
    };
    let horde_slot_templates = if mode == Horde { horde_slot_templates_for(data, &query.campaign) } else { Vec::new() };
    let slot_templates: Vec<RegionSlot> =
        region_slot_templates.into_iter().chain(foreign_slot_templates).chain(horde_slot_templates).collect();

    let chains = match restriction {
        Some(chains) => chains.clone(),
        None => collect_chains_for_slot_templates(data, &slot_templates, mode == Horde),
    };
    let SlotTemplateChains { candidate_chains, sources_by_chain, slot_types_by_chain, foreign_slot_chains, direct_chains } = chains;

    // A region chain only a shared chain set or superchain offers, that no availability set names, is one the game no
    // longer gives anybody. Chains a slot template names by key, foreign and horde slots are exempt.
    let is_retired_shared_chain = |chain: &str| mode == Normal && !direct_chains.contains(chain) && !foreign_slot_chains.contains(chain);
    let mut available_chains: Vec<String> = Vec::new();
    for chain in candidate_chains.iter() {
        let set_ids = data.availability_sets_by_chain.get(chain);
        match set_ids {
            Some(ids) if !ids.is_empty() => {
                let matched = ids.iter().any(|set_id| {
                    data.availabilities_by_set_id
                        .get(set_id)
                        .is_some_and(|rows| rows.iter().any(|row| availability_matches(row, query, lookups)))
                });
                if matched {
                    available_chains.push(chain.clone());
                }
            }
            _ => {
                if is_retired_shared_chain(chain) && query.include_chains_without_availability != Some(true) {
                    continue;
                }
                available_chains.push(chain.clone());
            }
        }
    }

    // A settlement type describes the settlement a slot belongs to; neither a foreign nor a horde slot has one.
    let mut settlement_type_keys = JsSet::default();
    if mode == Normal {
        for chain in &available_chains {
            for binding in data.settlement_type_bindings.get(chain).map_or(&[][..], Vec::as_slice) {
                settlement_type_keys.add(&binding.settlement_type);
            }
        }
    }
    let region_settlements: &[StartPosSettlement] =
        if mode == Normal { data.start_pos_settlements.get(&region_key).map_or(&[][..], Vec::as_slice) } else { &[] };
    for settlement in region_settlements {
        if let Some(t) = truthy(&settlement.settlement_type) {
            settlement_type_keys.add(t);
        }
    }
    let names: HashMap<&str, &str> = data.settlement_types.iter().map(|o| (o.key.as_str(), o.localized_name.as_str())).collect();
    let mut settlement_type_options: Vec<BuildingsOption> = settlement_type_keys
        .iter()
        .map(|key| BuildingsOption { key: key.clone(), localized_name: names.get(key.as_str()).copied().unwrap_or(key).to_string() })
        .collect();
    settlement_type_options.sort_by(|a, b| collation::compare(&a.key, &b.key));

    let culture_chains_bind = available_chains
        .iter()
        .filter(|chain| !is_chain_for_another_culture(data, chain, query.culture()))
        .any(|chain| data.settlement_type_bindings.get(chain).is_some_and(|b| !b.is_empty()));
    let settlement_type_disabled = mode != Normal || !culture_chains_bind;

    RegionChainContext {
        slot_templates,
        available_chains,
        sources_by_chain,
        slot_types_by_chain,
        foreign_slot_chains,
        settlement_type_options,
        settlement_type_disabled,
    }
}

/// `resolveForeignSlotTypes`: the foreign slot types the panel can browse, each with the filter values its buildings
/// name (a culture variant or an availability row).
pub fn resolve_foreign_slot_types(data: &BuiltBuildingsData) -> Vec<BuildingsForeignSlotTypeOption> {
    let mut types: Vec<&String> = data.foreign_slot_templates_by_type.keys().collect();
    types.sort_by(|a, b| collation::compare(a, b));
    let sorted = |set: HashSet<&str>| {
        let mut out: Vec<String> = set.into_iter().map(str::to_string).collect();
        out.sort_by(|a, b| cmp_utf16(a, b));
        out
    };
    types
        .into_iter()
        .map(|type_| {
            let slots = foreign_slot_templates_for_type(data, type_, "");
            let chains = collect_chains_for_slot_templates(data, &slots, false);
            let mut cultures: HashSet<&str> = HashSet::new();
            let mut subcultures: HashSet<&str> = HashSet::new();
            let mut factions: HashSet<&str> = HashSet::new();
            for chain in chains.candidate_chains.iter() {
                for level_key in data.level_keys_by_chain.get(chain).map_or(&[][..], Vec::as_slice) {
                    for variant in data.variants_by_level.get(level_key).map_or(&[][..], Vec::as_slice) {
                        if !variant.culture.is_empty() {
                            cultures.insert(&variant.culture);
                        }
                        if !variant.subculture.is_empty() {
                            subcultures.insert(&variant.subculture);
                        }
                        if !variant.faction.is_empty() {
                            factions.insert(&variant.faction);
                        }
                    }
                }
                for set_id in data.availability_sets_by_chain.get(chain).map_or(&[][..], Vec::as_slice) {
                    for row in data.availabilities_by_set_id.get(set_id).map_or(&[][..], Vec::as_slice) {
                        if !row.culture.is_empty() {
                            cultures.insert(&row.culture);
                        }
                        if !row.sub_culture.is_empty() {
                            subcultures.insert(&row.sub_culture);
                        }
                        if !row.faction.is_empty() {
                            factions.insert(&row.faction);
                        }
                    }
                }
            }
            let slot_templates: HashSet<&str> = slots.iter().map(|s| s.slot_template.as_str()).collect();
            BuildingsForeignSlotTypeOption {
                key: type_.clone(),
                localized_name: type_.clone(),
                slot_templates: sorted(slot_templates),
                cultures: sorted(cultures),
                subcultures: sorted(subcultures),
                factions: sorted(factions),
            }
        })
        .collect()
}

/// `resolveMaxBuildingSlotCount`: the total active settlement slots for the imported primary building (keyed by the
/// primary chain and its numeric level).
pub fn resolve_max_building_slot_count(data: &BuiltBuildingsData, primary_building: Option<&str>) -> Option<Num> {
    let level = data.levels_by_key.get(primary_building.filter(|p| !p.is_empty())?)?;
    data.campaign_building_chain_slot_unlocks_by_chain
        .get(&level.chain)?
        .iter()
        .find(|row| row.level.0 == level.level.0)
        .map(|row| row.active_slot_count)
}

/// A chain bound to more settlement types than this is a special building kept through conversion, not a site's own
/// settlement chain (`MAX_SITE_CHAIN_SETTLEMENT_TYPES`).
const MAX_SITE_CHAIN_SETTLEMENT_TYPES: usize = 2;

/// `resolveRegionSettlementSiteTypes`: the settlement types a region's site can take: those bound to a settlement chain
/// its primary slot can hold, sorted by the compat collation.
pub fn resolve_region_settlement_site_types(data: &BuiltBuildingsData, campaign: &str, region: &str) -> Vec<String> {
    let primary: Vec<RegionSlot> = data
        .region_slot_templates
        .get(&format!("{campaign}|{region}"))
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|slot| slot.slot_type == "primary")
        .cloned()
        .collect();
    let chains = collect_chains_for_slot_templates(data, &primary, false);
    let mut types: Vec<String> = Vec::new();
    for chain in chains.candidate_chains.iter() {
        let bound: Vec<&SettlementTypeBinding> =
            data.settlement_type_bindings.get(chain).map_or(&[][..], Vec::as_slice).iter().filter(|b| !b.exclude).collect();
        if bound.len() > MAX_SITE_CHAIN_SETTLEMENT_TYPES {
            continue;
        }
        for binding in bound {
            if !types.contains(&binding.settlement_type) {
                types.push(binding.settlement_type.clone());
            }
        }
    }
    types.sort_by(|a, b| collation::compare(a, b));
    types
}

/// `resolveCulturesWithoutChains`: the cultures this query would leave with an empty board; horde boards only. Derived
/// by running the query once per culture (choosing a culture clears the subculture, faction and settlement type).
pub fn resolve_cultures_without_chains(data: &BuiltBuildingsData, query: &BuildingsRegionQuery) -> Vec<String> {
    if query.board_mode() != BuildingsBoardMode::Horde {
        return Vec::new();
    }
    let lookups = Lookups::new(data);
    data.cultures
        .iter()
        .filter(|culture| {
            let candidate = BuildingsRegionQuery {
                culture: Some(culture.key.clone()),
                subculture: None,
                faction: None,
                settlement_type: None,
                ..query.clone()
            };
            !resolve_impl(data, &candidate, &lookups, true, None).has_bands
        })
        .map(|culture| culture.key.clone())
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// The region board

struct Resolved {
    view: Option<BuildingsRegionView>,
    /// Probe mode: whether at least one band would be drawn.
    has_bands: bool,
}

/// `resolveRegionBuildings`.
pub fn resolve_region_buildings(data: &BuiltBuildingsData, query: &BuildingsRegionQuery) -> BuildingsRegionView {
    let lookups = Lookups::new(data);
    resolve_impl(data, query, &lookups, false, None).view.expect("a view")
}

/// The board; with `probe` set it only answers whether any band would be drawn (no tile is built), which is all
/// `resolveCulturesWithoutChains` reads of it. With `restriction` set only those chains are resolved, and neither
/// upgrade edges nor the max slot count are computed.
fn resolve_impl(
    data: &BuiltBuildingsData,
    query: &BuildingsRegionQuery,
    lookups: &Lookups<'_>,
    probe: bool,
    restriction: Option<&SlotTemplateChains>,
) -> Resolved {
    let ctx = resolve_region_chain_context(data, query, lookups, restriction);
    let mode = query.board_mode();
    let normal = mode == BuildingsBoardMode::Normal;
    let region_key = format!("{}|{}", query.campaign, query.region);
    let region_settlements: &[StartPosSettlement] =
        if normal { data.start_pos_settlements.get(&region_key).map_or(&[][..], Vec::as_slice) } else { &[] };
    let selected_settlement_type = if normal { query.settlement_type.as_deref() } else { None };
    let selected_settlement_type = selected_settlement_type.filter(|s| !s.is_empty());

    let visible_chains: Vec<&String> = ctx
        .available_chains
        .iter()
        .filter(|chain| {
            if !normal {
                return true;
            }
            // A binding means "also allowed in that special settlement", not "only there".
            let Some(selected) = selected_settlement_type else { return true };
            let bindings = data.settlement_type_bindings.get(chain.as_str());
            let Some(bindings) = bindings.filter(|b| !b.is_empty()) else { return false };
            if bindings.iter().any(|b| b.settlement_type == selected && b.exclude) {
                return false;
            }
            bindings.iter().any(|b| b.settlement_type == selected && !b.exclude)
        })
        .filter(|chain| query.include_other_culture_chains == Some(true) || !is_chain_for_another_culture(data, chain, query.culture()))
        .collect();

    let mut existing_buildings: Vec<String> = Vec::new();
    let mut existing_set: HashSet<&str> = HashSet::new();
    for settlement in region_settlements {
        for building in &settlement.buildings {
            if existing_set.insert(building.as_str()) {
                existing_buildings.push(building.clone());
            }
        }
    }
    let mut disabled_levels: Vec<DisabledLevel> = Vec::new();
    // setKey -> chainKey -> tiles, in first-seen order
    let mut band_buckets: Vec<(String, Vec<(String, Vec<BuildingsTile>)>)> = Vec::new();
    let mut band_index: HashMap<String, usize> = HashMap::new();
    let mut visible_level_keys: HashSet<&str> = HashSet::new();
    let set_qualifies = |set_key: &str| data.sets.get(set_key).is_none_or(|s| s.show_in_ui) || query.include_hidden_sets == Some(true);

    for chain_key in &visible_chains {
        let chain = data.chains.get(chain_key.as_str());
        let slot_types = ctx.slot_types_by_chain.get(chain_key.as_str());
        let is_settlement_or_port_chain = mode != BuildingsBoardMode::Horde
            && slot_types.is_some_and(|t| !t.is_empty() && !t.contains("secondary") && !t.contains("foreign"));
        let is_horde_primary_chain = mode == BuildingsBoardMode::Horde && slot_types.is_some_and(|t| t.contains("horde_primary"));
        // `building_units_allowed` often repeats an unlock on every higher level that retains it.
        let mut recruitment_already_unlocked: HashSet<&str> = HashSet::new();

        for level_key in data.level_keys_by_chain.get(chain_key.as_str()).map_or(&[][..], Vec::as_slice) {
            let Some(level) = data.levels_by_key.get(level_key) else { continue };
            if !level.visible_in_ui && query.include_hidden_in_ui != Some(true) {
                continue;
            }
            let is_ruin = is_settlement_or_port_chain && level.level.0 == 0.0;
            if is_ruin && query.include_ruin_levels != Some(true) {
                continue;
            }
            // Horde slots number their tiers from 0.
            let horde_tier_row: Option<f64> = if mode != BuildingsBoardMode::Horde {
                None
            } else if is_horde_primary_chain {
                Some(level.level.0)
            } else {
                let requirement = level.primary_slot_level_requirement.0;
                let requirement = if requirement.is_nan() || requirement == 0.0 { 0.0 } else { requirement };
                Some(max0(requirement))
            };

            let picked = pick_culture_variant(data, level_key, query, lookups);
            if let Some(disabled_by) = picked.disabled_by {
                if !probe {
                    disabled_levels.push(DisabledLevel { level_key: level_key.clone(), variant: disabled_by.clone() });
                }
                continue;
            }
            let has_no_variant = picked.variant.is_none();
            if has_no_variant && query.include_levels_without_variant != Some(true) {
                continue;
            }
            let set_keys = resolve_sets_for_level(data, level_key, chain_key);
            if set_keys.is_empty() && query.include_unbanded_levels != Some(true) {
                continue;
            }
            let target_sets: Vec<String> = if set_keys.is_empty() { vec![NO_SET_KEY.to_string()] } else { set_keys };
            if probe {
                if target_sets.iter().any(|s| set_qualifies(s)) {
                    return Resolved { view: None, has_bands: true };
                }
                continue;
            }

            let variant = picked.variant;
            let loc = variant.and_then(|v| data.variant_loc.get(&variant_loc_key(level_key, &v.culture, &v.subculture, &v.faction)));
            let mut ownership: Vec<String> = Vec::new();
            for pack in data
                .ownership_content_packs_by_chain
                .get(chain_key.as_str())
                .into_iter()
                .chain(data.ownership_content_packs_by_level.get(level_key))
                .flatten()
            {
                if !ownership.contains(pack) {
                    ownership.push(pack.clone());
                }
            }
            let recruitable_rows: Vec<&BuildingUnitRow> = data
                .recruitable_by_level
                .get(level_key)
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter(|unit| match (unit.faction.as_deref().filter(|f| !f.is_empty()), query.faction()) {
                    (Some(unit_faction), Some(query_faction)) => unit_faction == query_faction,
                    _ => true,
                })
                .collect();
            let newly_recruitable: Vec<&BuildingUnitRow> =
                recruitable_rows.iter().copied().filter(|unit| recruitment_already_unlocked.insert(unit.unit_key.as_str())).collect();

            let slot_types_sorted: Option<Vec<String>> = Some(match slot_types {
                Some(t) => {
                    let mut v: Vec<String> = t.iter().cloned().collect();
                    v.sort_by(|a, b| cmp_utf16(a, b));
                    v
                }
                None => Vec::new(),
            });
            let slot_templates_sorted: Option<Vec<String>> = {
                let mut v: Vec<String> = Vec::new();
                for source in ctx.sources_by_chain.get(chain_key.as_str()).map_or(&[][..], Vec::as_slice) {
                    if let Some(rest) = source.strip_prefix("slot_template:") {
                        let template = rest.split(" via ").next().unwrap_or("");
                        if !v.iter().any(|t| t == template) {
                            v.push(template.to_string());
                        }
                    }
                }
                v.sort_by(|a, b| cmp_utf16(a, b));
                Some(v)
            };

            let is_duplicated = target_sets.len() > 1;
            for set_key in &target_sets {
                let tile = BuildingsTile {
                    level_key: level_key.clone(),
                    chain_key: chain_key.to_string(),
                    super_chain_key: chain.map(|c| c.super_chain.clone()).filter(|s| !s.is_empty()),
                    set_key: set_key.clone(),
                    clone_source_pack_path: None,
                    level: level.level,
                    // Horde chains are numbered from 0 throughout, so their first tier is already `I`.
                    roman_numeral: to_roman(if is_settlement_or_port_chain { level.level.0 } else { level.level.0 + 1.0 }),
                    level_row_values: Some(level.raw_values.clone()),
                    create_time: level.create_time,
                    create_cost: level.create_cost,
                    upkeep_cost: level.upkeep_cost,
                    food_cost: level.food_cost,
                    development_point_cost: level.development_point_cost,
                    only_in_capital: level.only_in_capital,
                    faction_unique: level.faction_unique,
                    visible_in_ui: level.visible_in_ui,
                    instance_key: level.instance_key.clone(),
                    instance_limit: level.instance_key.as_deref().filter(|k| !k.is_empty()).and_then(|k| data.instances.get(k).copied()),
                    ownership_content_packs: (!ownership.is_empty()).then(|| ownership.clone()),
                    title: loc.and_then(|l| l.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| level_key.clone()),
                    short_description: loc.and_then(|l| l.short.clone()),
                    long_description: loc.and_then(|l| l.long.clone()),
                    icon_url: None,
                    icon_path: variant.and_then(|v| v.icon.clone()),
                    variant: variant.cloned(),
                    variant_count: Num(picked.candidate_count as f64),
                    effects: data.effects_by_level.get(level_key).map_or_else(Vec::new, |e| e.iter().map(TileEffect::from).collect()),
                    garrison: data.garrison_by_level.get(level_key).map_or_else(Vec::new, |e| e.iter().map(TileUnit::from).collect()),
                    recruitable: newly_recruitable.iter().map(|u| TileUnit::from(*u)).collect(),
                    recruitable_rows: Some(recruitable_rows.iter().map(|u| TileUnit::from(*u)).collect()),
                    tier_row: Num(horde_tier_row.unwrap_or_else(|| tier_row_of(level, is_settlement_or_port_chain))),
                    is_existing_in_region: existing_set.contains(level_key.as_str()),
                    has_no_variant,
                    is_ruin,
                    is_settlement_or_port: is_settlement_or_port_chain,
                    is_duplicated_across_sets: is_duplicated,
                    is_foreign_slot: ctx.foreign_slot_chains.contains(chain_key.as_str()) || chain.is_some_and(|c| c.is_foreign_slot_chain),
                    slot_types: slot_types_sorted.clone(),
                    slot_templates: slot_templates_sorted.clone(),
                };
                let at = *band_index.entry(set_key.clone()).or_insert_with(|| {
                    band_buckets.push((set_key.clone(), Vec::new()));
                    band_buckets.len() - 1
                });
                let chains = &mut band_buckets[at].1;
                match chains.iter_mut().find(|entry| entry.0 == chain_key.as_str()) {
                    Some(entry) => entry.1.push(tile),
                    None => chains.push((chain_key.to_string(), vec![tile])),
                }
            }
            visible_level_keys.insert(level_key.as_str());
        }
    }
    if probe {
        return Resolved { view: None, has_bands: false };
    }

    let mut bands: Vec<BuildingsSetBand> = band_buckets
        .into_iter()
        .map(|(set_key, chain_buckets)| {
            let set = data.sets.get(&set_key);
            let mut columns: Vec<BuildingsChainColumn> = chain_buckets
                .into_iter()
                .map(|(chain_key, mut tiles)| {
                    tiles.sort_by(|a, b| by_difference(a.level.0, b.level.0));
                    BuildingsChainColumn {
                        localized_name: data.chains.get(&chain_key).map_or_else(|| chain_key.clone(), |c| c.localized_name.clone()),
                        sort_order: data.chains.get(&chain_key).map_or(Num(0.0), |c| c.sort_order),
                        sources: ctx.sources_by_chain.get(&chain_key).cloned().unwrap_or_default(),
                        chain_key,
                        tiles,
                    }
                })
                .collect();
            columns.sort_by(|a, b| by_difference(a.sort_order.0, b.sort_order.0).then_with(|| collation::compare(&a.chain_key, &b.chain_key)));
            BuildingsSetBand {
                localized_name: set.map_or_else(
                    || if set_key == NO_SET_KEY { "Unassigned".to_string() } else { set_key.clone() },
                    |s| s.localized_name.clone(),
                ),
                clone_source_pack_path: None,
                colour_r: set.map_or(Num(90.0), |s| s.colour_r),
                colour_g: set.map_or(Num(90.0), |s| s.colour_g),
                colour_b: set.map_or(Num(90.0), |s| s.colour_b),
                // The unassigned bucket has no row to sort on and belongs last.
                sort_order: set.map_or(Num(9_007_199_254_740_991.0), |s| s.sort_order),
                show_in_ui: set.is_none_or(|s| s.show_in_ui),
                columns,
                set_key,
            }
        })
        .filter(|band| band.show_in_ui || query.include_hidden_sets == Some(true))
        .collect();
    bands.sort_by(|a, b| by_difference(a.sort_order.0, b.sort_order.0).then_with(|| collation::compare(&a.set_key, &b.set_key)));

    // --- upgrade edges
    let mut edges: Vec<BuildingsUpgradeEdge> = Vec::new();
    let mut explicit_pairs: HashSet<String> = HashSet::new();
    let edges_wanted = restriction.is_none();
    for upgrade in data.upgrades.iter().filter(|_| edges_wanted) {
        if !visible_level_keys.contains(upgrade.from.as_str()) || !visible_level_keys.contains(upgrade.to.as_str()) {
            continue;
        }
        let from_level = data.levels_by_key.get(&upgrade.from).map_or(0.0, |l| l.level.0);
        let to_level = data.levels_by_key.get(&upgrade.to).map_or(0.0, |l| l.level.0);
        // Runs lower level to higher throughout vanilla; kept so a mod that inverts a row still draws a sane arrow.
        let (lower, higher) = if from_level <= to_level { (&upgrade.from, &upgrade.to) } else { (&upgrade.to, &upgrade.from) };
        if !explicit_pairs.insert(format!("{lower}->{higher}")) {
            continue;
        }
        edges.push(BuildingsUpgradeEdge {
            from_level_key: lower.clone(),
            to_level_key: higher.clone(),
            raw: Some(upgrade.clone()),
            is_implicit: false,
        });
    }
    // An implicit edge fills in a chain the upgrade junction says nothing about; it stands down wherever the junction
    // has already spoken for either end.
    let explicit_sources: HashSet<String> = edges.iter().map(|e| e.from_level_key.clone()).collect();
    let explicit_targets: HashSet<String> = edges.iter().map(|e| e.to_level_key.clone()).collect();
    for chain_key in visible_chains.iter().filter(|_| edges_wanted) {
        let level_keys: Vec<&String> = data
            .level_keys_by_chain
            .get(chain_key.as_str())
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter(|k| visible_level_keys.contains(k.as_str()))
            .collect();
        for index in 0..level_keys.len().saturating_sub(1) {
            let (from, to) = (level_keys[index], level_keys[index + 1]);
            let pair = format!("{from}->{to}");
            if explicit_pairs.contains(&pair) {
                continue;
            }
            // Two levels the DB gives the same level number are alternatives, not a sequence.
            let level_of = |k: &str| data.levels_by_key.get(k).map_or(0.0, |l| l.level.0);
            if level_of(from) == level_of(to) {
                continue;
            }
            if explicit_sources.contains(from.as_str()) || explicit_targets.contains(to.as_str()) {
                continue;
            }
            explicit_pairs.insert(pair);
            edges.push(BuildingsUpgradeEdge { from_level_key: from.clone(), to_level_key: to.clone(), raw: None, is_implicit: true });
        }
    }

    let max_slot_count =
        if restriction.is_none() { resolve_max_building_slot_count(data, query.primary_building.as_deref()) } else { None };
    Resolved {
        view: Some(BuildingsRegionView {
            query: query.clone(),
            building_frame_url: None,
            bands,
            edges,
            cultures_without_chains: Vec::new(),
            settlement_type_options: ctx.settlement_type_options,
            settlement_type_disabled: ctx.settlement_type_disabled,
            disabled_levels,
            existing_buildings,
            slot_templates: ctx.slot_templates,
            max_slot_count,
        }),
        has_bands: true,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Landmarks

/// The filters of the map's Landmarks view. An absent or empty culture, subculture or faction means all.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsLandmarksQuery {
    pub campaign: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub culture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub subculture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub faction: Option<String>,
    pub include_settlements_and_ports: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LandmarkAudienceKind {
    Culture,
    Subculture,
    Faction,
}

row_view! {
    pub struct LandmarkAudienceEntry {
        pub kind: LandmarkAudienceKind,
        pub key: String,
        pub localized_name: String,
    }
}

row_view! {
    /// Who gets a version of a level, whatever the filters: a whole culture or subculture where all its factions do, else
    /// the factions. Empty when nobody does.
    pub struct LandmarkAudience {
        pub is_everyone: bool,
        pub entries: Vec<LandmarkAudienceEntry>,
    }
}

row_view! {
    /// What one culture variant makes of a level, and who gets it.
    pub struct LandmarkVersion {
        pub title: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub short_description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub long_description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon_path: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon_url: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub variant: Option<BuildingVariantRow>,
        pub audience: LandmarkAudience,
    }
}

row_view! {
    pub struct LandmarkLevel {
        /// The versions the filter's factions get, the one most of them get first; its tile shows that one. Never empty.
        pub versions: Vec<LandmarkVersion>,
        /// Whether factions outside the filter get yet another version.
        pub has_other_versions: bool,
        /// Whether the level needs exactly the filter's faction, or with no faction its subculture. False with neither.
        pub is_specific: bool,
    }
}

row_view! {
    /// A region with its landmark levels: chains in band then column order, the levels of a chain ascending.
    pub struct BuildingsLandmarkRegion {
        pub region: String,
        pub tiles: Vec<BuildingsTile>,
        /// By level key.
        pub levels: JsRecord<LandmarkLevel>,
    }
}

/// How narrow a requirement for a building is, the broadest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Breadth {
    Everyone,
    Culture,
    Subculture,
    Faction,
}

impl Breadth {
    /// The breadth of a row, by the narrowest column it names.
    fn of(culture: &str, subculture: &str, faction: &str) -> Self {
        if !faction.is_empty() {
            Breadth::Faction
        } else if !subculture.is_empty() {
            Breadth::Subculture
        } else if !culture.is_empty() {
            Breadth::Culture
        } else {
            Breadth::Everyone
        }
    }
}

fn availability_rows<'a>(data: &'a BuiltBuildingsData, chain: &str) -> impl Iterator<Item = &'a AvailabilityRow> {
    data.availability_sets_by_chain.get(chain).into_iter().flatten().filter_map(|id| data.availabilities_by_set_id.get(id)).flatten()
}

/// The variants that show the level, not those that disable it.
fn showing_variants<'a>(data: &'a BuiltBuildingsData, level: &str) -> impl Iterator<Item = &'a BuildingVariantRow> {
    data.variants_by_level.get(level).into_iter().flatten().filter(|variant| !variant.disables)
}

/// How narrow the requirement is that lets the filter have a level. Both the chain's availability and the level's
/// variants have to let the filter in, so the narrower of the two is the requirement. Each is as broad as its broadest
/// row that does: vanilla repeats some factions beside a row for their whole subculture, and those buildings are not the
/// faction's own.
fn requirement_of(data: &BuiltBuildingsData, lookups: &Lookups<'_>, chain: &str, level: &str, filter: &BuildingsRegionQuery) -> Breadth {
    let available = availability_rows(data, chain)
        .filter(|row| availability_matches(row, filter, lookups))
        .map(|row| Breadth::of(&row.culture, &row.sub_culture, &row.faction))
        .min()
        .unwrap_or(Breadth::Everyone);
    let shown = showing_variants(data, level)
        .filter(|variant| variant_matches(variant, filter, lookups))
        .map(|variant| Breadth::of(&variant.culture, &variant.subculture, &variant.faction))
        .min()
        .unwrap_or(Breadth::Everyone);
    available.max(shown)
}

/// Finds who gets a landmark level, by asking the panel's own rules for each faction.
struct AudienceResolver<'a> {
    data: &'a BuiltBuildingsData,
    lookups: &'a Lookups<'a>,
    /// Each faction with the query that picks exactly it.
    factions: Vec<(&'a BuildingsFactionOption, BuildingsRegionQuery)>,
}

impl<'a> AudienceResolver<'a> {
    fn new(data: &'a BuiltBuildingsData, lookups: &'a Lookups<'a>, campaign: &str) -> Self {
        // Quest and rebel factions hold no regions, and would keep a culture from ever being complete.
        let factions = data
            .factions
            .iter()
            .filter(|f| !f.is_quest_faction && !f.is_rebel && !f.culture.is_empty())
            .map(|f| {
                let query = BuildingsRegionQuery {
                    campaign: campaign.to_string(),
                    culture: Some(f.culture.clone()),
                    subculture: Some(f.subculture.clone()),
                    faction: Some(f.key.clone()),
                    ..Default::default()
                };
                (f, query)
            })
            .collect();
        AudienceResolver { data, lookups, factions }
    }

    /// The factions (by index) that may build the chain at all.
    fn factions_of_chain(&self, chain: &str) -> Vec<usize> {
        let sets = self.data.availability_sets_by_chain.get(chain).filter(|ids| !ids.is_empty());
        let rows: Option<Vec<&AvailabilityRow>> =
            sets.map(|ids| ids.iter().filter_map(|id| self.data.availabilities_by_set_id.get(id)).flatten().collect());
        let mut other_culture: HashMap<&str, bool> = HashMap::new();
        (0..self.factions.len())
            .filter(|&at| {
                let (faction, query) = &self.factions[at];
                rows.as_ref().is_none_or(|rows| rows.iter().any(|row| availability_matches(row, query, self.lookups)))
                    && !*other_culture
                        .entry(faction.culture.as_str())
                        .or_insert_with(|| is_chain_for_another_culture(self.data, chain, Some(&faction.culture)))
            })
            .collect()
    }

    /// The versions of a level the filter's factions get. Shows the first one on the tile.
    fn resolve(&self, tile: &mut BuildingsTile, chain_factions: &[usize], filter: &BuildingsRegionQuery) -> LandmarkLevel {
        struct Group<'v> {
            variant: &'v BuildingVariantRow,
            members: HashSet<usize>,
            /// How many of the members the filter allows.
            wanted: usize,
        }
        let allows = |wanted: Option<&str>, value: &str| wanted.is_none_or(|w| w == value);
        let same = |a: &BuildingVariantRow, b: &BuildingVariantRow| a.culture == b.culture && a.subculture == b.subculture && a.faction == b.faction;
        let mut groups: Vec<Group<'a>> = Vec::new();
        for &at in chain_factions {
            let (faction, query) = &self.factions[at];
            let Some(variant) = pick_culture_variant(self.data, &tile.level_key, query, self.lookups).variant else { continue };
            let group = match groups.iter().position(|g| same(g.variant, variant)) {
                Some(found) => &mut groups[found],
                None => {
                    groups.push(Group { variant, members: HashSet::new(), wanted: 0 });
                    groups.last_mut().expect("just pushed")
                }
            };
            group.members.insert(at);
            if allows(filter.culture(), &faction.culture) && allows(filter.subculture(), &faction.subculture) && allows(filter.faction(), &faction.key) {
                group.wanted += 1;
            }
        }
        groups.sort_by_key(|g| std::cmp::Reverse(g.wanted));
        let has_other_versions = groups.iter().any(|g| g.wanted == 0);
        let mut versions: Vec<LandmarkVersion> = groups
            .iter()
            .filter(|g| g.wanted > 0)
            .map(|g| {
                show_variant(self.data, tile, g.variant);
                version_of(tile, self.audience(&g.members))
            })
            .collect();
        match versions.first().and_then(|v| v.variant.clone()) {
            Some(first) => show_variant(self.data, tile, &first),
            None => {
                // No ordinary faction of the filter gets the level: the tile stays as the panel's rules made it. A quest or
                // rebel faction picked by name gets just that.
                let picked = filter.faction().and_then(|key| self.data.factions.iter().find(|f| f.key == key));
                let entries = picked.map(|f| LandmarkAudienceEntry {
                    kind: LandmarkAudienceKind::Faction,
                    key: f.key.clone(),
                    localized_name: f.localized_name.clone(),
                });
                versions.push(version_of(tile, LandmarkAudience { is_everyone: false, entries: entries.into_iter().collect() }));
            }
        }
        let is_specific = self.is_specific(tile, filter);
        LandmarkLevel { versions, has_other_versions, is_specific }
    }

    /// Whether the level needs exactly the filter's faction, or with no faction its subculture.
    fn is_specific(&self, tile: &BuildingsTile, filter: &BuildingsRegionQuery) -> bool {
        let picked = if filter.faction().is_some() {
            Breadth::Faction
        } else if filter.subculture().is_some() {
            Breadth::Subculture
        } else {
            return false;
        };
        requirement_of(self.data, self.lookups, &tile.chain_key, &tile.level_key, filter) == picked
    }

    fn audience(&self, members: &HashSet<usize>) -> LandmarkAudience {
        if members.len() == self.factions.len() {
            return LandmarkAudience { is_everyone: true, entries: Vec::new() };
        }

        // A culture or subculture is named once, and only when none of its factions is left out.
        let mut partial_cultures: HashSet<&str> = HashSet::new();
        let mut partial_subcultures: HashSet<&str> = HashSet::new();
        for (at, (faction, _)) in self.factions.iter().enumerate() {
            if !members.contains(&at) {
                partial_cultures.insert(&faction.culture);
                partial_subcultures.insert(&faction.subculture);
            }
        }
        let mut entries: Vec<LandmarkAudienceEntry> = Vec::new();
        for (at, (faction, _)) in self.factions.iter().enumerate() {
            if !members.contains(&at) {
                continue;
            }
            let (kind, key, localized_name) = if !partial_cultures.contains(faction.culture.as_str()) {
                let option = self.data.cultures.iter().find(|o| o.key == faction.culture);
                (LandmarkAudienceKind::Culture, &faction.culture, option.map_or(&faction.culture, |o| &o.localized_name))
            } else if !partial_subcultures.contains(faction.subculture.as_str()) {
                let option = self.data.subcultures.iter().find(|o| o.key == faction.subculture);
                (LandmarkAudienceKind::Subculture, &faction.subculture, option.map_or(&faction.subculture, |o| &o.localized_name))
            } else {
                (LandmarkAudienceKind::Faction, &faction.key, &faction.localized_name)
            };
            if !entries.iter().any(|e| e.kind == kind && e.key == *key) {
                entries.push(LandmarkAudienceEntry { kind, key: key.clone(), localized_name: localized_name.clone() });
            }
        }
        entries.sort_by(|a, b| {
            (a.kind as u8).cmp(&(b.kind as u8)).then_with(|| collation::compare(&a.localized_name, &b.localized_name)).then_with(|| cmp_utf16(&a.key, &b.key))
        });
        LandmarkAudience { is_everyone: false, entries }
    }
}

/// Per campaign, the regions that hold a landmark chain, each with only those chains. A chain is a landmark when exactly
/// one region of the campaign offers it and no campaign offers it in more than one region. Only region slot templates
/// count (not foreign slots).
#[derive(Debug, Default)]
pub struct LandmarkIndex {
    campaigns: HashMap<String, Vec<(String, SlotTemplateChains)>>,
}

impl LandmarkIndex {
    pub fn build(data: &BuiltBuildingsData) -> Self {
        // Regions share slot template sets, and expanding their chain sets is the costly part.
        let mut memo: HashMap<String, Arc<SlotTemplateChains>> = HashMap::new();
        let mut regions: Vec<(&str, &str, Arc<SlotTemplateChains>)> = Vec::new();
        let mut region_counts: HashMap<(String, &str), usize> = HashMap::new();
        for (region_key, slots) in data.region_slot_templates.iter() {
            let Some((campaign, region)) = region_key.split_once('|') else { continue };
            let template_key: String = slots.iter().map(|s| format!("{}\u{1}{}\u{2}", s.slot_template, s.slot_type)).collect();
            let chains = memo.entry(template_key).or_insert_with(|| Arc::new(collect_chains_for_slot_templates(data, slots, false))).clone();
            for chain in chains.candidate_chains.iter() {
                *region_counts.entry((chain.clone(), campaign)).or_insert(0) += 1;
            }
            regions.push((campaign, region, chains));
        }
        let shared: HashSet<&str> = region_counts.iter().filter(|(_, count)| **count > 1).map(|((chain, _), _)| chain.as_str()).collect();

        let mut campaigns: HashMap<String, Vec<(String, SlotTemplateChains)>> = HashMap::new();
        for (campaign, region, chains) in regions {
            let mut own = SlotTemplateChains {
                candidate_chains: JsSet::default(),
                sources_by_chain: HashMap::new(),
                slot_types_by_chain: HashMap::new(),
                foreign_slot_chains: HashSet::new(),
                direct_chains: HashSet::new(),
            };
            for chain in chains.candidate_chains.iter().filter(|chain| !shared.contains(chain.as_str())) {
                own.candidate_chains.add(chain);
                if let Some(sources) = chains.sources_by_chain.get(chain) {
                    own.sources_by_chain.insert(chain.clone(), sources.clone());
                }
                if let Some(slot_types) = chains.slot_types_by_chain.get(chain) {
                    own.slot_types_by_chain.insert(chain.clone(), slot_types.clone());
                }
                if chains.direct_chains.contains(chain) {
                    own.direct_chains.insert(chain.clone());
                }
            }
            if !own.candidate_chains.index.is_empty() {
                campaigns.entry(campaign.to_string()).or_default().push((region.to_string(), own));
            }
        }
        for regions in campaigns.values_mut() {
            regions.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
        }
        LandmarkIndex { campaigns }
    }
}

fn version_of(tile: &BuildingsTile, audience: LandmarkAudience) -> LandmarkVersion {
    LandmarkVersion {
        title: tile.title.clone(),
        short_description: tile.short_description.clone(),
        long_description: tile.long_description.clone(),
        icon_path: tile.icon_path.clone(),
        icon_url: None,
        variant: tile.variant.clone(),
        audience,
    }
}

/// Swaps the variant a tile shows, with the texts and icon it gives.
fn show_variant(data: &BuiltBuildingsData, tile: &mut BuildingsTile, variant: &BuildingVariantRow) {
    let loc = data.variant_loc.get(&variant_loc_key(&tile.level_key, &variant.culture, &variant.subculture, &variant.faction));
    tile.title = loc.and_then(|l| l.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| tile.level_key.clone());
    tile.short_description = loc.and_then(|l| l.short.clone());
    tile.long_description = loc.and_then(|l| l.long.clone());
    tile.icon_path = variant.icon.clone();
    tile.variant = Some(variant.clone());
}

/// The query for a culture, subculture or faction of a campaign, without a region. A faction or subculture picked on its
/// own still belongs to one culture; without it the culture rules would not apply and every other culture's generic
/// building would match.
fn landmark_filter(
    data: &BuiltBuildingsData,
    lookups: &Lookups<'_>,
    campaign: &str,
    culture: Option<&str>,
    subculture: Option<&str>,
    faction: Option<&str>,
) -> BuildingsRegionQuery {
    let subculture = subculture.or_else(|| {
        let faction = faction?;
        data.factions.iter().find(|f| f.key == faction).map(|f| f.subculture.as_str()).filter(|s| !s.is_empty())
    });
    let culture = culture
        .or_else(|| subculture.and_then(|s| lookups.culture_of_subculture(s)))
        .or_else(|| faction.and_then(|f| lookups.culture_of_faction(f)));
    BuildingsRegionQuery {
        campaign: campaign.to_string(),
        culture: culture.map(str::to_string),
        subculture: subculture.map(str::to_string),
        faction: faction.map(str::to_string),
        ..Default::default()
    }
}

/// The landmarks of one culture, subculture or faction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LandmarkCount {
    /// Those that need exactly it.
    pub own: u32,
    /// Those the map shows with it picked.
    pub total: u32,
}

/// The landmarks of each culture, subculture and faction, by key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LandmarkCounts {
    pub cultures: BTreeMap<String, LandmarkCount>,
    pub subcultures: BTreeMap<String, LandmarkCount>,
    pub factions: BTreeMap<String, LandmarkCount>,
}

/// Counts the campaign's landmark chains for each culture, subculture and faction picked alone: the chains
/// [`resolve_landmarks`] answers, and of those the ones that need exactly it (for a subculture or faction, the specific
/// ones).
pub fn count_landmarks(data: &BuiltBuildingsData, index: &LandmarkIndex, campaign: &str, include_settlements_and_ports: bool) -> LandmarkCounts {
    struct Chain<'a> {
        key: &'a str,
        has_availability: bool,
        levels: Vec<&'a str>,
        /// What its rows name by their narrowest column; nothing else can be a requirement.
        named: HashSet<(Breadth, &'a str)>,
    }
    // The rules of `resolve_region_chain_context` and `resolve_impl` that do not depend on who asks.
    let mut chains: Vec<Chain<'_>> = Vec::new();
    for (_, region_chains) in index.campaigns.get(campaign).map_or(&[][..], Vec::as_slice) {
        for chain in region_chains.candidate_chains.iter() {
            let has_availability = data.availability_sets_by_chain.get(chain).is_some_and(|ids| !ids.is_empty());
            if !has_availability && !region_chains.direct_chains.contains(chain) {
                continue;
            }
            let is_settlement_or_port =
                region_chains.slot_types_by_chain.get(chain).is_some_and(|t| !t.is_empty() && !t.contains("secondary") && !t.contains("foreign"));
            if is_settlement_or_port && !include_settlements_and_ports {
                continue;
            }
            let is_listed = |level_key: &str| {
                data.levels_by_key.get(level_key).is_some_and(|l| l.visible_in_ui && !(is_settlement_or_port && l.level.0 == 0.0))
                    && resolve_sets_for_level(data, level_key, chain).iter().any(|set| data.sets.get(set).is_none_or(|s| s.show_in_ui))
            };
            let levels: Vec<&str> =
                data.level_keys_by_chain.get(chain).into_iter().flatten().map(String::as_str).filter(|level| is_listed(level)).collect();
            let named = availability_rows(data, chain)
                .map(|row| (row.culture.as_str(), row.sub_culture.as_str(), row.faction.as_str()))
                .chain(
                    levels
                        .iter()
                        .flat_map(|level| showing_variants(data, level))
                        .map(|v| (v.culture.as_str(), v.subculture.as_str(), v.faction.as_str())),
                )
                .map(|(culture, subculture, faction)| match Breadth::of(culture, subculture, faction) {
                    Breadth::Everyone => (Breadth::Everyone, ""),
                    Breadth::Culture => (Breadth::Culture, culture),
                    Breadth::Subculture => (Breadth::Subculture, subculture),
                    Breadth::Faction => (Breadth::Faction, faction),
                })
                .collect();
            chains.push(Chain { key: chain, has_availability, levels, named });
        }
    }

    let lookups = Lookups::new(data);
    let count = |breadth: Breadth, key: &str| {
        let only = |wanted: Breadth| (breadth == wanted).then_some(key);
        let filter = landmark_filter(data, &lookups, campaign, only(Breadth::Culture), only(Breadth::Subculture), only(Breadth::Faction));
        let mut count = LandmarkCount::default();
        for chain in &chains {
            if (chain.has_availability && !availability_rows(data, chain.key).any(|row| availability_matches(row, &filter, &lookups)))
                || is_chain_for_another_culture(data, chain.key, filter.culture())
            {
                continue;
            }
            let mut shown = chain.levels.iter().filter(|level| pick_culture_variant(data, level, &filter, &lookups).variant.is_some()).peekable();
            count.total += u32::from(shown.peek().is_some());
            let is_own = chain.named.contains(&(breadth, key))
                && shown.any(|level| requirement_of(data, &lookups, chain.key, level, &filter) == breadth);
            count.own += u32::from(is_own);
        }
        (key.to_string(), count)
    };
    LandmarkCounts {
        cultures: data.cultures.iter().map(|c| count(Breadth::Culture, &c.key)).collect(),
        subcultures: data.subcultures.iter().map(|s| count(Breadth::Subculture, &s.key)).collect(),
        factions: data.factions.iter().map(|f| count(Breadth::Faction, &f.key)).collect(),
    }
}

/// The landmark levels of every region of the campaign that the filters leave anything in, by the rules of the Buildings
/// panel with every `include*` option off.
pub fn resolve_landmarks(data: &BuiltBuildingsData, index: &LandmarkIndex, query: &BuildingsLandmarksQuery) -> Vec<BuildingsLandmarkRegion> {
    let lookups = Lookups::new(data);
    let mut region_query =
        landmark_filter(data, &lookups, &query.campaign, truthy(&query.culture), truthy(&query.subculture), truthy(&query.faction));

    let audience_resolver = AudienceResolver::new(data, &lookups, &query.campaign);
    let mut out = Vec::new();
    for (region, chains) in index.campaigns.get(&query.campaign).map_or(&[][..], Vec::as_slice) {
        region_query.region.clone_from(region);
        let Some(view) = resolve_impl(data, &region_query, &lookups, false, Some(chains)).view else { continue };
        // Chains in the order first seen; a level bound to several sets appears once.
        let mut by_chain: Vec<(String, Vec<BuildingsTile>)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for tile in view.bands.into_iter().flat_map(|band| band.columns).flat_map(|column| column.tiles) {
            if tile.is_settlement_or_port && !query.include_settlements_and_ports {
                continue;
            }
            if !seen.insert(tile.level_key.clone()) {
                continue;
            }
            let tile = BuildingsTile { level_row_values: None, recruitable_rows: None, ..tile };
            match by_chain.iter_mut().find(|entry| entry.0 == tile.chain_key) {
                Some(entry) => entry.1.push(tile),
                None => by_chain.push((tile.chain_key.clone(), vec![tile])),
            }
        }
        let mut levels: JsRecord<LandmarkLevel> = JsRecord::new();
        let mut tiles: Vec<BuildingsTile> = Vec::new();
        for (chain, mut chain_tiles) in by_chain {
            chain_tiles.sort_by(|a, b| by_difference(a.level.0, b.level.0));
            let chain_factions = audience_resolver.factions_of_chain(&chain);
            for tile in &mut chain_tiles {
                let level = audience_resolver.resolve(tile, &chain_factions, &region_query);
                levels.insert(&tile.level_key, level);
            }
            tiles.append(&mut chain_tiles);
        }
        if !tiles.is_empty() {
            out.push(BuildingsLandmarkRegion { region: region.clone(), tiles, levels });
        }
    }
    out
}
