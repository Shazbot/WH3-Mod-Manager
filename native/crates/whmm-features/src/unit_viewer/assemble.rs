//! `buildUnitViewerData` ported: units, groups, constants, lord options, agent subtype units, character experience,
//! abilities and visual parts from the merged tables. Every rule (who wins a duplicated key, which sort, which
//! fallback) is the TypeScript's.
use super::extract::{RawUnits, Row};
use super::Num;
use crate::effects::{js_number, strip_loc_img_tags};
use crate::skills::{js_round, JsObject};
use crate::visuals::{normalize_pack_file_path, resolve_text_replacements, to_variant_mesh_definition_path};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use whmm_core::collation::compare;
use whmm_core::js::{js_trim, lower, number_to_string};

pub type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Bucket that collects units the game does not assign to a roster group.
const EXTENDED_ROSTER_GROUP_KEY: &str = "campaign_exclusives";
const UNASSIGNED: &str = "__unassigned";

/// Only used when `ui_unit_group_parents` has no usable `order` column to sort on.
const UI_UNIT_GROUP_FALLBACK_ORDER: &[&str] = &[
    "commander",
    "heroes_agents",
    "infantry",
    "missile_infantry",
    "cavalry_chariots",
    "missile_cavalry_chariots",
    "monster_beasts",
    "missile_monster_beasts",
    "flying_war_machine",
    "artillery_war_machines",
    "constructs",
];

const USED_STAT_ICON_KEYS: &[&str] = &[
    "scalar_charge_speed",
    "scalar_missile_damage_ap",
    "scalar_missile_damage_base",
    "scalar_missile_explosion_damage_ap",
    "scalar_missile_explosion_damage_base",
    "scalar_missile_range",
    "scalar_speed",
    "stat_ammo",
    "stat_armour",
    "stat_bonus_vs_infantry",
    "stat_bonus_vs_large",
    "stat_charge_bonus",
    "stat_health",
    "stat_mass",
    "stat_melee_attack",
    "stat_melee_damage_ap",
    "stat_melee_damage_base",
    "stat_melee_defence",
    "stat_missile_block_chance",
    "stat_missile_damage_over_time",
    "stat_morale",
    "stat_reloading",
    "stat_resistance_all",
    "stat_resistance_flame",
    "stat_resistance_magic",
    "stat_resistance_missile",
    "stat_resistance_physical",
    "stat_weapon_damage",
];

const FATIGUE_LEVELS: &[&str] = &[
    "threshold_fresh",
    "threshold_active",
    "threshold_winded",
    "threshold_tired",
    "threshold_very_tired",
    "threshold_exhausted",
];

// ---------------------------------------------------------------------------------------------------------------
// Output shapes (`src/unitViewer/types.ts`)

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerEntity")]
pub struct Entity {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub walk_speed: Num,
    pub run_speed: Num,
    pub fly_speed: Num,
    pub charge_speed: Num,
    pub mass: Num,
    pub hit_points: Num,
    pub size: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerEngineRider")]
pub struct EngineRider {
    pub attachment_point: String,
    pub variant_mesh_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation_table: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerVisualPart")]
pub struct VisualPart {
    /// `crew`, `rider`, `mount` or `engine`.
    pub role: String,
    pub label: String,
    pub variant_mesh_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub animation_table: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rider_attachment_point: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draught_attachment_point: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_riders: Option<Vec<EngineRider>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tech_anim_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerMeleeWeapon")]
pub struct MeleeWeapon {
    pub key: String,
    pub base_damage: Num,
    pub ap_damage: Num,
    pub bonus_vs_large: Num,
    pub bonus_vs_infantry: Num,
    pub attack_interval: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub splash_target_size: Option<String>,
    pub splash_max_attacks: Num,
    pub is_magical: bool,
    pub ignition_amount: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerProjectile")]
pub struct Projectile {
    pub key: String,
    pub range: Num,
    pub base_damage: Num,
    pub ap_damage: Num,
    pub projectile_number: Num,
    pub shots_per_volley: Num,
    pub burst_size: Num,
    pub base_reload_time: Num,
    pub bonus_vs_large: Num,
    pub bonus_vs_infantry: Num,
    pub explosion_base_damage: Num,
    pub explosion_ap_damage: Num,
    pub explosion_radius: Num,
    pub is_magical: bool,
    pub ignition_amount: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerMissileWeapon")]
pub struct MissileWeapon {
    pub key: String,
    pub use_secondary_ammo_pool: bool,
    pub projectile: Projectile,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAbilityStats")]
pub struct AbilityStats {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cooldown: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_range: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wom_cost: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub miscast_chance: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_range: Option<Num>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAbilityBonus")]
pub struct AbilityBonus {
    pub key: String,
    pub compare_key: String,
    pub label: String,
    pub value_text: String,
    pub numeric_value: Num,
    pub value_suffix: String,
    pub is_positive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAdditionalUiEffect")]
pub struct AdditionalUiEffect {
    pub key: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_order: Option<Num>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAbilityTooltip")]
pub struct AbilityTooltip {
    pub key: String,
    pub name: String,
    pub description: String,
    pub source_type_name: String,
    pub lore_group_name: String,
    pub ability_type_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overpower_option: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    pub stats: AbilityStats,
    pub bonuses: Vec<AbilityBonus>,
    pub additional_ui_effects: Vec<AdditionalUiEffect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAbility")]
pub struct Ability {
    pub key: String,
    pub passive: bool,
    pub is_spell: bool,
    pub tooltip: AbilityTooltip,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAttribute")]
pub struct Attribute {
    pub key: String,
    pub name: String,
    pub description: String,
    /// Always present in practice; absent only for an empty attribute key (the TypeScript's `!` lies there).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerGroundEffect")]
pub struct GroundEffect {
    pub ground_type: String,
    pub stat: String,
    pub multiplier: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerVariantDetails")]
pub struct VariantDetails {
    pub tech_folder: String,
    pub variant_filename: String,
    pub low_poly_filename: String,
    pub mount_scale: String,
    pub scale: String,
    pub scale_variation: String,
    pub super_low_poly_filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerFactionColour")]
pub struct FactionColour {
    pub faction: String,
    pub subculture: String,
    pub primary: String,
    pub secondary: String,
    pub tertiary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerVariantColour")]
pub struct VariantColour {
    pub faction: String,
    pub subculture: String,
    pub soldier_type: String,
    pub primary: String,
    pub secondary: String,
    pub tertiary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerPainterVariantContext")]
pub struct PainterVariantContext {
    pub unit_key: String,
    pub faction: String,
    pub variant_name: String,
    pub unit_variant_name: String,
    pub unit_card: String,
    pub variant_details: VariantDetails,
    pub available_factions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Shared: hundreds of units show the same few lists, and a list holds up to every faction of the game.
    pub faction_colours: Option<Arc<Vec<FactionColour>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_variant_colours: Option<Vec<VariantColour>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerUnitModel")]
pub struct UnitModel {
    pub key: String,
    pub land_unit_key: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_base_unit: Option<String>,
    pub caste: String,
    pub category: String,
    pub num_men: Num,
    pub multiplayer_cost: Num,
    pub recruitment_cost: Num,
    pub upkeep_cost: Num,
    pub barrier_health: Num,
    pub is_renown: bool,
    pub is_high_threat: bool,
    pub can_siege: bool,
    pub can_skirmish: bool,
    pub accuracy: Num,
    pub armour: Num,
    pub shield_block: Num,
    pub charge_bonus: Num,
    pub melee_attack: Num,
    pub melee_defence: Num,
    pub leadership: Num,
    pub bonus_hit_points: Num,
    pub num_mounts: Num,
    pub num_engines: Num,
    pub reload: Num,
    pub primary_ammo: Num,
    pub secondary_ammo: Num,
    pub fire_resistance: Num,
    pub magic_resistance: Num,
    pub physical_resistance: Num,
    pub missile_resistance: Num,
    pub ward_save: Num,
    pub ground_stat_effect_group: String,
    pub ground_stat_effects: Vec<GroundEffect>,
    pub base_entity: Entity,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_entity: Option<Entity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engine_entity: Option<Entity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub articulated_entity: Option<Entity>,
    pub melee_weapon: MeleeWeapon,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_missile_weapon: Option<MissileWeapon>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary_missile_weapon: Option<MissileWeapon>,
    pub unit_card_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_mesh_path: Option<String>,
    pub visual_parts: Vec<VisualPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub painter_variant_context: Option<PainterVariantContext>,
    pub attributes: Vec<Attribute>,
    pub abilities: Vec<Ability>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerExperienceBonus")]
pub struct ExperienceBonus {
    pub stat: String,
    pub growth_rate: Num,
    pub growth_scalar: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerRankBonus")]
pub struct RankBonus {
    pub rank: Num,
    pub fatigue_modifier: Num,
    pub multiplayer_fixed_cost: Num,
    pub multiplayer_cost_multiplier: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerSizeScaling")]
pub struct SizeScaling {
    pub stat: String,
    pub size: String,
    pub single_entity_value: Num,
    pub multi_entity_value: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerConstants")]
pub struct Constants {
    pub experience_bonuses: Vec<ExperienceBonus>,
    pub rank_bonuses: Vec<RankBonus>,
    pub fatigue_effects: JsObject<JsObject<Num>>,
    pub fatigue_morale: JsObject<Num>,
    pub size_scaling: Vec<SizeScaling>,
    pub stat_icon_paths: JsObject<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerCatalogUnit")]
pub struct CatalogUnit {
    pub key: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_name: Option<String>,
    pub category: String,
    pub caste: String,
    pub subculture_keys: Vec<String>,
    pub ui_group_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_card_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_mesh_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_pack_path: Option<String>,
    /// The mod that added the unit; absent for a vanilla unit ([`super::variants::mod_changes`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub added_by: Option<String>,
    /// The other mods that change the unit, in application order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[specta(optional)]
    pub modified_by: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerCatalogGroup")]
pub struct CatalogGroup {
    pub key: String,
    pub name: String,
    pub units: Vec<CatalogUnit>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerUiGroup")]
pub struct UiGroup {
    pub key: String,
    pub name: String,
    pub order: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerLordOption")]
pub struct LordOption {
    pub subtype: String,
    pub name: String,
    pub associated_unit: String,
    pub subculture_keys: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub associated_unit_by_subculture: Option<JsObject<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerAgentSubtypeUnit")]
pub struct AgentSubtypeUnit {
    pub associated_unit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub associated_unit_by_subculture: Option<JsObject<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerCharacterExperienceTier")]
pub struct CharacterExperienceTier {
    pub agent_key: String,
    pub rank: Num,
    pub experience_threshold: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign_key: Option<String>,
    pub for_army: bool,
    pub for_navy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerPermittedSubtype")]
pub struct PermittedSubtype {
    pub faction: String,
    pub agent_key: String,
    pub subtype: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerCharacterExperience")]
pub struct CharacterExperience {
    pub tiers: Vec<CharacterExperienceTier>,
    pub permitted_subtypes: Vec<PermittedSubtype>,
}

/// What `buildUnitViewerData` returns, minus the stat icon bytes (the load plan covers those).
#[derive(Debug)]
pub struct Built {
    pub groups: Vec<CatalogGroup>,
    pub unit_groups: Vec<UiGroup>,
    /// In `main_units` order.
    pub units: Vec<UnitModel>,
    pub unit_index: HashMap<String, usize>,
    pub constants: Constants,
    /// Parallel to `units`: the ability and attribute icons of each unit (deduplicated, in order).
    pub icon_paths: Vec<Vec<String>>,
    pub lord_options: Vec<LordOption>,
    pub agent_subtype_units: JsObject<AgentSubtypeUnit>,
    pub character_experience: CharacterExperience,
}

impl Built {
    pub fn unit(&self, key: &str) -> Option<&UnitModel> {
        self.unit_index.get(key).map(|&i| &self.units[i])
    }
}

// ---------------------------------------------------------------------------------------------------------------
// JS helpers

/// `Number(text)`; `None` is NaN.
fn number_of(text: &str) -> Option<f64> {
    js_number(text)
}

/// `asNumber`: a finite `Number(value)`, otherwise 0.
fn as_number(text: &str) -> f64 {
    number_of(text).filter(|n| n.is_finite()).unwrap_or(0.0)
}

/// `asBool` of a table text.
fn as_bool(text: &str) -> bool {
    text == "true" || text == "1"
}

fn num(text: &str) -> Num {
    Num(as_number(text))
}

fn rs<'a>(row: Option<Row<'a>>, name: &str) -> &'a str {
    row.map_or("", |r| r.s(name))
}

fn rn(row: Option<Row<'_>>, name: &str) -> f64 {
    as_number(rs(row, name))
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn positive(value: f64) -> Option<Num> {
    (value > 0.0).then_some(Num(value))
}

fn dedupe(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values.into_iter().filter(|v| seen.insert(v.clone())).collect()
}

/// `record[key] = value` on an ordered object: an existing key keeps its position.
fn put<V>(object: &mut Vec<(String, V)>, key: &str, value: V) {
    match object.iter().position(|(k, _)| k == key) {
        Some(at) => object[at].1 = value,
        None => object.push((key.to_string(), value)),
    }
}

fn is_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0
}

/// `stripGameMarkup`.
pub fn strip_game_markup(value: &str) -> String {
    let text = value.replace("\\n", "\n");
    let text = strip_loc_img_tags(&text);
    let text = strip_style_tags(&text);
    js_trim(&text).to_string()
}

/// `replace(/\[\[\/?(?:b|i|col(?::[^\]]+)?)\]\]/gi, "")`.
fn strip_style_tags(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let close_at = |at: usize| chars.get(at) == Some(&']') && chars.get(at + 1) == Some(&']');
    // The end of a tag that starts at `i`, if one does.
    let tag_end = |i: usize| -> Option<usize> {
        if !(chars.get(i) == Some(&'[') && chars.get(i + 1) == Some(&'[')) {
            return None;
        }
        let mut j = i + 2;
        if chars.get(j) == Some(&'/') {
            j += 1;
        }
        let name = |at: usize| chars.get(at).map(char::to_ascii_lowercase);
        match name(j) {
            Some('b') | Some('i') if close_at(j + 1) => Some(j + 3),
            Some('c') if name(j + 1) == Some('o') && name(j + 2) == Some('l') => {
                let k = j + 3;
                if close_at(k) {
                    return Some(k + 2);
                }
                if chars.get(k) != Some(&':') {
                    return None;
                }
                let mut m = k + 1;
                while m < chars.len() && chars[m] != ']' {
                    m += 1;
                }
                (m > k + 1 && close_at(m)).then_some(m + 2)
            }
            _ => None,
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        match tag_end(i) {
            Some(end) => i = end,
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// `resolveGameText`.
pub fn resolve_game_text(value: &str, get: GetLoc<'_>) -> String {
    let resolved = resolve_text_replacements(Some(value), get).filter(|r| !r.is_empty());
    strip_game_markup(resolved.as_deref().unwrap_or(value))
}

fn loc_or(get: GetLoc<'_>, key: &str, fallback: &str) -> String {
    get(key).filter(|t| !t.is_empty()).unwrap_or_else(|| fallback.to_string())
}

/// `resolveGameText(getLoc(key) || fallback)`.
fn loc_text(get: GetLoc<'_>, key: &str, fallback: &str) -> String {
    resolve_game_text(&loc_or(get, key, fallback), get)
}

fn normalize_hex_colour(value: &str) -> Option<String> {
    let trimmed = js_trim(value);
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_lowercase()))
}

fn normalize_packed_colour_rgb(value: &str) -> Option<String> {
    let raw = js_trim(value);
    if raw.is_empty() {
        return None;
    }
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        let parsed = number_of(raw)?;
        if parsed.abs() <= 9007199254740991.0 {
            // `(parsed >>> 0) & 0xffffff`
            let rgb = (parsed as i64).rem_euclid(1 << 24);
            return Some(format!("#{rgb:06x}"));
        }
    }
    normalize_hex_colour(raw)
}

fn normalize_rgb_components(red: &str, green: &str, blue: &str) -> Option<String> {
    let mut out = String::from("#");
    for component in [red, green, blue] {
        let v = number_of(js_trim(component))?;
        if !is_integer(v) || !(0.0..=255.0).contains(&v) {
            return None;
        }
        out.push_str(&format!("{:02x}", v as u32));
    }
    Some(out)
}

fn faction_uniform_colour(row: Row<'_>, field: &str) -> Option<String> {
    normalize_packed_colour_rgb(row.s(field)).or_else(|| normalize_hex_colour(row.s(&format!("{field}_hex"))))
}

fn unit_variant_colour(row: Row<'_>, prefix: &str) -> Option<String> {
    normalize_hex_colour(row.s(&format!("{prefix}_colour_hex"))).or_else(|| {
        normalize_rgb_components(
            row.s(&format!("{prefix}_colour_r")),
            row.s(&format!("{prefix}_colour_g")),
            row.s(&format!("{prefix}_colour_b")),
        )
    })
}

fn is_placeholder_vmd(path: &str) -> bool {
    let lowered = lower(path);
    let Some(stem) = lowered.strip_suffix(".variantmeshdefinition") else { return false };
    let name = stem.rsplit('\\').next().unwrap_or(stem);
    // `(^|\\)dummy[^\\]*\.variantmeshdefinition$`: the last segment starts with `dummy`
    name.starts_with("dummy") && !stem.ends_with('\\')
}

/// `getTechAnimPaths`: candidate `tech` anims holding an engine's `ap_*` bones.
pub fn tech_anim_paths(model_path: &str, tech_folder: &str) -> Option<Vec<String>> {
    let lowered = lower(model_path);
    let extension = [".wsmodel", ".rigid_model_v2", ".variantmeshdefinition"].into_iter().find(|e| lowered.ends_with(e))?;
    let without = &model_path[..model_path.len() - extension.len()];
    let split = without.rfind('\\')?;
    let (dir, stem) = (&without[..split], &without[split + 1..]);
    if stem.is_empty() {
        return None;
    }
    let mut candidates: Vec<String> = Vec::new();
    let folder = normalize_pack_file_path(tech_folder);
    let folder = folder.trim_end_matches('\\');
    if !folder.is_empty() {
        let lowered_folder = lower(folder);
        let owner = lowered_folder
            .strip_suffix("\\tech")
            .and_then(|head| head.rsplit('\\').next())
            .filter(|o| !o.is_empty())
            .map(|_| {
                let head = &folder[..folder.len() - "\\tech".len()];
                head.rsplit('\\').next().unwrap_or(head).to_string()
            });
        candidates.push(format!("{folder}\\{stem}.anim"));
        if let Some(owner) = owner {
            candidates.push(format!("{folder}\\{owner}_01.anim"));
            candidates.push(format!("{folder}\\{owner}.anim"));
        }
    }
    // VMDs live in a shared folder, so only geometry files get the "<model dir>\tech\" guess.
    if extension != ".variantmeshdefinition" {
        candidates.push(format!("{dir}\\tech\\{stem}.anim"));
    }
    if candidates.is_empty() {
        return None;
    }
    Some(dedupe(candidates.into_iter().map(|c| lower(&c))))
}

// ---------------------------------------------------------------------------------------------------------------
// Row indexes

/// `indexRows`: rows by a one column key, empty keys skipped, a later row replaces an earlier one in place.
struct Index<'a> {
    map: HashMap<&'a str, Row<'a>>,
    order: Vec<&'a str>,
}

impl<'a> Index<'a> {
    fn new(raw: &'a RawUnits, table: &str, key: &str) -> Index<'a> {
        let mut map = HashMap::new();
        let mut order = Vec::new();
        for row in raw.rows(table) {
            let k = row.s(key);
            if k.is_empty() {
                continue;
            }
            if map.insert(k, row).is_none() {
                order.push(k);
            }
        }
        Index { map, order }
    }

    fn get(&self, key: &str) -> Option<Row<'a>> {
        self.map.get(key).copied()
    }

    fn has(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    fn entries(&self) -> impl Iterator<Item = (&'a str, Row<'a>)> + '_ {
        self.order.iter().map(|k| (*k, self.map[k]))
    }
}

/// `groupRows`: every row under its key, in table order.
struct Groups<'a> {
    map: HashMap<&'a str, Vec<Row<'a>>>,
    order: Vec<&'a str>,
}

impl<'a> Groups<'a> {
    fn new(raw: &'a RawUnits, table: &str, key: &str) -> Groups<'a> {
        let mut map: HashMap<&str, Vec<Row>> = HashMap::new();
        let mut order = Vec::new();
        for row in raw.rows(table) {
            let k = row.s(key);
            if k.is_empty() {
                continue;
            }
            let group = map.entry(k).or_default();
            if group.is_empty() {
                order.push(k);
            }
            group.push(row);
        }
        Groups { map, order }
    }

    fn get(&self, key: &str) -> &[Row<'a>] {
        self.map.get(key).map_or(&[], Vec::as_slice)
    }
}

fn to_entity(row: Option<Row<'_>>) -> Option<Entity> {
    let row = row?;
    Some(Entity {
        key: row.s("key").to_string(),
        kind: row.s("type").to_string(),
        walk_speed: num(row.s("walk_speed")),
        run_speed: num(row.s("run_speed")),
        fly_speed: num(row.s("fly_speed")),
        charge_speed: num(row.s("charge_speed")),
        mass: num(row.s("mass")),
        hit_points: num(row.s("hit_points")),
        size: row.s("size").to_string(),
    })
}

fn to_melee_weapon(row: Option<Row<'_>>) -> MeleeWeapon {
    MeleeWeapon {
        key: rs(row, "key").to_string(),
        base_damage: Num(rn(row, "damage")),
        ap_damage: Num(rn(row, "ap_damage")),
        bonus_vs_large: Num(rn(row, "bonus_v_large")),
        bonus_vs_infantry: Num(rn(row, "bonus_v_infantry")),
        attack_interval: Num(rn(row, "melee_attack_interval")),
        splash_target_size: non_empty(rs(row, "splash_attack_target_size")),
        splash_max_attacks: Num(rn(row, "splash_attack_max_attacks")),
        is_magical: as_bool(rs(row, "is_magical")),
        ignition_amount: Num(rn(row, "ignition_amount")),
    }
}

fn build_projectile(row: Option<Row<'_>>, explosions: &Index<'_>) -> Option<Projectile> {
    let row = row?;
    let explosion = explosions.get(row.s("explosion_type"));
    let at_least_one = |name: &str| Num(rn(Some(row), name).max(1.0));
    let ignition = rn(Some(row), "ignition_amount");
    Some(Projectile {
        key: row.s("key").to_string(),
        range: Num(rn(Some(row), "effective_range")),
        base_damage: Num(rn(Some(row), "damage")),
        ap_damage: Num(rn(Some(row), "ap_damage")),
        projectile_number: at_least_one("projectile_number"),
        shots_per_volley: at_least_one("shots_per_volley"),
        burst_size: at_least_one("burst_size"),
        base_reload_time: Num(rn(Some(row), "base_reload_time")),
        bonus_vs_large: Num(rn(Some(row), "bonus_v_large")),
        bonus_vs_infantry: Num(rn(Some(row), "bonus_v_infantry")),
        explosion_base_damage: Num(rn(explosion, "detonation_damage")),
        explosion_ap_damage: Num(rn(explosion, "detonation_damage_ap")),
        explosion_radius: Num(rn(explosion, "detonation_radius")),
        is_magical: as_bool(row.s("is_magical")) || as_bool(rs(explosion, "is_magical")),
        ignition_amount: Num(if ignition != 0.0 { ignition } else { rn(explosion, "ignition_amount") }),
    })
}

fn build_missile_weapon(
    key: &str,
    weapons: &Index<'_>,
    projectiles: &Index<'_>,
    explosions: &Index<'_>,
) -> Option<MissileWeapon> {
    let weapon = weapons.get(key)?;
    let projectile = build_projectile(projectiles.get(weapon.s("default_projectile")), explosions)?;
    Some(MissileWeapon {
        key: key.to_string(),
        use_secondary_ammo_pool: as_bool(weapon.s("use_secondary_ammo_pool")),
        projectile,
    })
}

fn normalize_icon_path(icon_name: &str) -> Option<String> {
    if icon_name.is_empty() {
        return None;
    }
    let lowered = lower(icon_name);
    let has_extension = [".png", ".jpg", ".jpeg", ".webp"].iter().any(|e| lowered.ends_with(e));
    let with_extension = if has_extension { icon_name.to_string() } else { format!("{icon_name}.png") };
    Some(lower(&format!("ui\\battle ui\\ability_icons\\{with_extension}")))
}

fn normalize_ui_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut previous_separator = false;
    for c in path.chars() {
        let c = if c == '/' { '\\' } else { c };
        if c == '\\' {
            if previous_separator {
                continue;
            }
            previous_separator = true;
        } else {
            previous_separator = false;
        }
        out.push(c);
    }
    lower(&out)
}

/// `getBonusValuePresentation`: (text, numeric value, suffix).
fn bonus_presentation(how: &str, value: f64, key: &str) -> (String, f64, &'static str) {
    let two_decimals = |v: f64| if is_integer(v) { v } else { js_round(v * 100.0) / 100.0 };
    let sign = |v: f64| if v > 0.0 { "+" } else { "" };
    if how == "mult" {
        let percentage = two_decimals((value - 1.0) * 100.0);
        return (format!("{}{}%", sign(percentage), number_to_string(percentage)), percentage, "%");
    }
    let rounded = two_decimals(value);
    let suffix = if key.starts_with("scalar_") { "%" } else { "" };
    (format!("{}{}{suffix}", sign(rounded), number_to_string(rounded)), rounded, suffix)
}

fn split_attribute_text(value: &str, fallback: &str, get: GetLoc<'_>) -> (String, String) {
    let text = resolve_game_text(value, get);
    let mut parts = text.split("||");
    let name = parts.next().unwrap_or("");
    let description = parts.collect::<Vec<_>>().join("||");
    (if name.is_empty() { fallback.to_string() } else { name.to_string() }, description)
}

fn caste_sort_order(caste: &str) -> u8 {
    match lower(caste).as_str() {
        "lord" => 0,
        "hero" => 1,
        _ => 2,
    }
}

fn ui_group_key(caste: &str, parent_group_key: &str, parents: &Index<'_>) -> String {
    let normalized = lower(js_trim(caste));
    if normalized == "lord" && parent_group_key == "heroes_agents" && parents.has("commander") {
        return "commander".into();
    }
    if normalized == "hero" && parent_group_key == "commander" && parents.has("heroes_agents") {
        return "heroes_agents".into();
    }
    if parents.has(parent_group_key) { parent_group_key.to_string() } else { EXTENDED_ROSTER_GROUP_KEY.to_string() }
}

fn number_ordering(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

// ---------------------------------------------------------------------------------------------------------------
// Character experience

/// `Number.isSafeInteger(Number(value))`.
fn safe_integer(value: Option<&str>) -> Option<f64> {
    let v = number_of(value?)?;
    (is_integer(v) && v.abs() <= 9007199254740991.0).then_some(v)
}

fn character_experience(raw: &RawUnits) -> CharacterExperience {
    // Compound keys: the last row of each complete key wins, at its own position in the table.
    let mut tier_rows: HashMap<String, (Row<'_>, usize)> = HashMap::new();
    for (order, row) in raw.rows("character_experience_skill_tiers_tables").enumerate() {
        let agent_key = js_trim(row.s("agent_key"));
        let Some(rank) = safe_integer(row.get("skill_rank")) else { continue };
        let campaign_key = js_trim(row.s("optional_campaign_key"));
        if rank < 0.0 {
            continue;
        }
        let key = format!(
            "{}|{}|{}|{}|{}",
            lower(agent_key),
            number_to_string(rank),
            lower(campaign_key),
            u8::from(as_bool(row.s("for_army"))),
            u8::from(as_bool(row.s("for_navy")))
        );
        tier_rows.insert(key, (row, order));
    }
    let mut ordered: Vec<(Row<'_>, usize)> = tier_rows.into_values().collect();
    ordered.sort_by_key(|(_, order)| *order);
    let tiers = ordered
        .into_iter()
        .filter_map(|(row, _)| {
            let rank = safe_integer(row.get("skill_rank"))?;
            let threshold = row.get("experience_threshold").and_then(number_of).filter(|t| t.is_finite() && *t >= 0.0)?;
            Some(CharacterExperienceTier {
                agent_key: js_trim(row.s("agent_key")).to_string(),
                rank: Num(rank),
                experience_threshold: Num(threshold),
                campaign_key: non_empty(js_trim(row.s("optional_campaign_key"))),
                for_army: as_bool(row.s("for_army")),
                for_navy: as_bool(row.s("for_navy")),
            })
        })
        .collect();

    let mut permitted: HashMap<String, (Row<'_>, usize)> = HashMap::new();
    for (order, row) in raw.rows("faction_agent_permitted_subtypes_tables").enumerate() {
        let faction = js_trim(row.s("faction"));
        let agent = js_trim(row.s("agent"));
        let subtype = js_trim(row.s("subtype"));
        if faction.is_empty() || agent.is_empty() || subtype.is_empty() {
            continue;
        }
        permitted.insert(format!("{}|{}|{}", lower(faction), lower(agent), lower(subtype)), (row, order));
    }
    let mut ordered: Vec<(Row<'_>, usize)> = permitted.into_values().collect();
    ordered.sort_by_key(|(_, order)| *order);
    let permitted_subtypes = ordered
        .into_iter()
        .filter(|(row, _)| !as_bool(row.s("mod_disabled")))
        .map(|(row, _)| PermittedSubtype {
            faction: js_trim(row.s("faction")).to_string(),
            agent_key: js_trim(row.s("agent")).to_string(),
            subtype: js_trim(row.s("subtype")).to_string(),
        })
        .collect();
    CharacterExperience { tiers, permitted_subtypes }
}

// ---------------------------------------------------------------------------------------------------------------
// Abilities

struct AbilityTables<'a> {
    abilities: Index<'a>,
    special_abilities: Index<'a>,
    ability_phases: Groups<'a>,
    phases: Index<'a>,
    phase_stat_effects: HashMap<&'a str, Vec<Row<'a>>>,
    ui_unit_stats: Index<'a>,
    additional_effects_by_ability: Groups<'a>,
    additional_effects: Index<'a>,
    cache: RefCell<HashMap<(String, bool), Option<Ability>>>,
}

impl<'a> AbilityTables<'a> {
    fn new(raw: &'a RawUnits) -> Self {
        let mut phase_stat_effects: HashMap<&str, Vec<Row>> = HashMap::new();
        for row in raw.rows("special_ability_phase_stat_effects_tables") {
            let (phase, stat, how) = (row.s("phase"), row.s("stat"), row.s("how"));
            if phase.is_empty() || stat.is_empty() || how.is_empty() {
                continue;
            }
            let effects = phase_stat_effects.entry(phase).or_default();
            match effects.iter().position(|e| e.s("stat") == stat && e.s("how") == how) {
                Some(at) => effects[at] = row,
                None => effects.push(row),
            }
        }
        AbilityTables {
            abilities: Index::new(raw, "unit_abilities_tables", "key"),
            special_abilities: Index::new(raw, "unit_special_abilities_tables", "key"),
            ability_phases: Groups::new(raw, "special_ability_to_special_ability_phase_junctions_tables", "special_ability"),
            phases: Index::new(raw, "special_ability_phases_tables", "id"),
            phase_stat_effects,
            ui_unit_stats: Index::new(raw, "ui_unit_stats_tables", "key"),
            additional_effects_by_ability: Groups::new(raw, "unit_abilities_to_additional_ui_effects_juncs_tables", "ability"),
            additional_effects: Index::new(raw, "unit_abilities_additional_ui_effects_tables", "key"),
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// `getBuiltAbility`: built once per (key, isSpell), cloned out.
    fn get(&self, key: &str, is_spell: bool, get: GetLoc<'_>) -> Option<Ability> {
        if let Some(hit) = self.cache.borrow().get(&(key.to_string(), is_spell)) {
            return hit.clone();
        }
        let built = self.build(key, is_spell, get);
        self.cache.borrow_mut().insert((key.to_string(), is_spell), built.clone());
        built
    }

    fn build(&self, key: &str, is_spell: bool, get: GetLoc<'_>) -> Option<Ability> {
        let ability = self.abilities.get(key);
        let special = self.special_abilities.get(key);
        if ability.is_none() && special.is_none() {
            return None;
        }
        let ability_type = rs(ability, "type");
        let source_type = rs(ability, "source_type");
        let phase_ids = dedupe(
            self.ability_phases.get(key).iter().map(|r| r.s("phase").to_string()).filter(|p| !p.is_empty()),
        );
        let mut bonuses: Vec<AbilityBonus> = Vec::new();
        for phase_id in &phase_ids {
            for effect in self.phase_stat_effects.get(phase_id.as_str()).map_or(&[][..], Vec::as_slice) {
                let (stat, how) = (effect.s("stat"), effect.s("how"));
                if stat.is_empty() || how.is_empty() {
                    continue;
                }
                let value = as_number(effect.s("value"));
                let (value_text, numeric_value, suffix) = bonus_presentation(how, value, stat);
                bonuses.push(AbilityBonus {
                    key: format!("{phase_id}:{stat}:{how}"),
                    compare_key: format!("{stat}:{how}"),
                    label: loc_text(get, &format!("unit_stat_localisations_onscreen_name_{stat}"), stat),
                    value_text,
                    numeric_value: Num(numeric_value),
                    value_suffix: suffix.to_string(),
                    is_positive: (how == "mult" && value >= 1.0) || (how != "mult" && value >= 0.0),
                    icon_path: non_empty(&normalize_ui_path(rs(self.ui_unit_stats.get(stat), "icon"))),
                });
            }
            let fatigue_change_ratio = rn(self.phases.get(phase_id), "fatigue_change_ratio");
            if fatigue_change_ratio != 0.0 {
                let per_second = js_round(fatigue_change_ratio * 100.0);
                bonuses.push(AbilityBonus {
                    key: format!("{phase_id}:fatigue_change_ratio"),
                    compare_key: "fatigue_change_ratio".into(),
                    label: loc_text(get, "random_localisation_strings_string_fatigue", "Vigour per second"),
                    value_text: format!("{}{}%", if per_second > 0.0 { "+" } else { "" }, number_to_string(per_second)),
                    numeric_value: Num(per_second),
                    value_suffix: "%".into(),
                    is_positive: per_second >= 0.0,
                    icon_path: None,
                });
            }
        }
        let mut additional: Vec<AdditionalUiEffect> = dedupe(
            self.additional_effects_by_ability
                .get(key)
                .iter()
                .map(|r| r.s("effect").to_string())
                .filter(|e| !e.is_empty()),
        )
        .into_iter()
        .map(|effect_key| {
            let effect = self.additional_effects.get(&effect_key);
            AdditionalUiEffect {
                text: loc_text(get, &format!("unit_abilities_additional_ui_effects_localised_text_{effect_key}"), &effect_key),
                sort_order: effect.map(|e| num(e.s("sort_order"))),
                effect_state: non_empty(rs(effect, "effect_state")),
                key: effect_key,
            }
        })
        .collect();
        additional.sort_by(|a, b| {
            number_ordering(a.sort_order.map_or(0.0, |n| n.0), b.sort_order.map_or(0.0, |n| n.0))
        });
        let special_number = |name: &str| rn(special, name);
        Some(Ability {
            key: key.to_string(),
            passive: as_bool(rs(special, "passive")),
            is_spell,
            tooltip: AbilityTooltip {
                key: key.to_string(),
                name: loc_text(get, &format!("unit_abilities_onscreen_name_{key}"), key),
                description: loc_text(get, &format!("unit_abilities_tooltip_text_{key}"), ""),
                source_type_name: loc_text(get, &format!("unit_ability_source_types_name_{source_type}"), source_type),
                lore_group_name: String::new(),
                ability_type_name: loc_text(get, &format!("unit_ability_types_onscreen_name_{ability_type}"), ability_type),
                overpower_option: non_empty(rs(ability, "overpower_option")),
                icon_path: normalize_icon_path(rs(ability, "icon_name")),
                stats: AbilityStats {
                    range: positive(special_number("target_intercept_range")),
                    cooldown: positive(special_number("recharge_time")),
                    duration: positive(special_number("active_time")),
                    effect_range: positive(special_number("effect_range")),
                    wom_cost: positive(special_number("mana_cost")),
                    miscast_chance: positive(special_number("miscast_chance")).map(|n| Num(n.0 * 100.0)),
                    min_range: positive(special_number("min_range")),
                },
                bonuses,
                additional_ui_effects: additional,
            },
        })
    }

    /// Every stat some phase effect names (their icons are kept).
    fn phase_stats(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.phase_stat_effects.values().flatten().map(|e| e.s("stat")).filter(|s| !s.is_empty())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The build

/// Rows from mod packs and who they came from: `originPackPathByUnit` after the land unit override.
pub fn origin_pack_paths(raw: &RawUnits) -> HashMap<String, String> {
    use super::extract::table_index;
    let mut by_unit: HashMap<String, String> = HashMap::new();
    let mut by_land: HashMap<String, String> = HashMap::new();
    for (table, key, map) in [("main_units_tables", "unit", 0), ("land_units_tables", "key", 1)] {
        for chunk in &raw.tables[table_index(table)] {
            let Some(origin) = &chunk.origin else { continue };
            for row in 0..chunk.rows {
                let value = Row { chunk, row }.s(key);
                if !value.is_empty() {
                    if map == 0 { &mut by_unit } else { &mut by_land }.insert(value.to_string(), origin.clone());
                }
            }
        }
    }
    for row in raw.rows("main_units_tables") {
        let (unit, land) = (row.s("unit"), row.s("land_unit"));
        if unit.is_empty() || land.is_empty() {
            continue;
        }
        if let Some(origin) = by_land.get(land) {
            by_unit.insert(unit.to_string(), origin.clone());
        }
    }
    by_unit
}

/// `buildUnitViewerData`.
pub fn build(raw: &RawUnits, get: GetLoc<'_>, origins: &HashMap<String, String>) -> Built {
    let land_units = Index::new(raw, "land_units_tables", "key");
    let entities = Index::new(raw, "battle_entities_tables", "key");
    let mounts = Index::new(raw, "mounts_tables", "key");
    let engines = Index::new(raw, "battlefield_engines_tables", "key");
    let articulated = Index::new(raw, "land_unit_articulated_vehicles_tables", "key");
    let variants = Index::new(raw, "variants_tables", "variant_name");
    // Engines without a VMD variant reference their model by key here (e.g. war wagons -> .wsmodel).
    let mut animated_lod_models: HashMap<String, (String, f64)> = HashMap::new();
    for row in raw.rows("warscape_animated_lod_tables") {
        let animated = lower(row.s("animated"));
        let filename = normalize_pack_file_path(row.s("filename"));
        let lowered = lower(&filename);
        if animated.is_empty() || filename.is_empty() || !(lowered.ends_with(".wsmodel") || lowered.ends_with(".rigid_model_v2")) {
            continue;
        }
        let range = as_number(row.s("range"));
        match animated_lod_models.get(&animated) {
            Some((_, current)) if range >= *current => {}
            _ => {
                animated_lod_models.insert(animated, (filename, range));
            }
        }
    }
    let personality_junctions = Groups::new(raw, "land_units_to_battle_personalities_junctions_tables", "land_unit");
    let personalities = Index::new(raw, "battle_personalities_tables", "key");
    let armour = Index::new(raw, "unit_armour_types_tables", "key");
    let shields = Index::new(raw, "unit_shield_types_tables", "key");
    let melee_weapons = Index::new(raw, "melee_weapons_tables", "key");
    let missile_weapons = Index::new(raw, "missile_weapons_tables", "key");
    let projectiles = Index::new(raw, "projectiles_tables", "key");
    let explosions = Index::new(raw, "projectiles_explosions_tables", "key");
    let factions = Index::new(raw, "factions_tables", "key");
    let agent_subtypes = Index::new(raw, "agent_subtypes_tables", "key");
    let agent_subtype_overrides = Groups::new(raw, "agent_subtype_subculture_overrides_tables", "subtype");
    let unit_variants = Groups::new(raw, "unit_variants_tables", "unit");
    let unit_variant_colours = Groups::new(raw, "unit_variants_colours_tables", "unit_variant");
    let custom_battle_mounts = Groups::new(raw, "units_custom_battle_mounts_tables", "mounted_unit");
    let permissions = Groups::new(raw, "units_custom_battle_permissions_tables", "unit");
    let direct_abilities = Groups::new(raw, "land_units_to_unit_abilites_junctions_tables", "land_unit");
    let attributes_by_group = Groups::new(raw, "unit_attributes_to_groups_junctions_tables", "attribute_group");
    let ability_groups_by_unit = Groups::new(raw, "special_ability_groups_to_units_junctions_tables", "unit");
    let abilities_by_group =
        Groups::new(raw, "special_ability_groups_to_unit_abilities_junctions_tables", "special_ability_groups");
    let ability_tables = AbilityTables::new(raw);
    let ground_effects_by_group = Groups::new(raw, "ground_type_to_stat_effects_tables", "affected_group");
    let ui_unit_groupings = Index::new(raw, "ui_unit_groupings_tables", "key");
    let ui_unit_group_parents = Index::new(raw, "ui_unit_group_parents_tables", "key");
    let experience_bonus_rows = Index::new(raw, "unit_experience_bonuses_tables", "stat");
    let rank_bonus_rows = Index::new(raw, "unit_stats_land_experience_bonuses_tables", "xp_level");

    let mut used_stat_icon_keys: HashSet<&str> = USED_STAT_ICON_KEYS.iter().copied().collect();
    used_stat_icon_keys.extend(ability_tables.phase_stats());
    // `${stat}|${size}` replaces in place
    let mut size_scaling_rows: Vec<(String, Row<'_>)> = Vec::new();
    for row in raw.rows("unit_stat_to_size_scaling_values_tables") {
        put(&mut size_scaling_rows, &format!("{}|{}", row.s("stat"), row.s("size")), row);
    }
    let one_if_zero = |text: &str| {
        let v = as_number(text);
        Num(if v != 0.0 { v } else { 1.0 })
    };
    let mut constants = Constants {
        experience_bonuses: experience_bonus_rows
            .entries()
            .map(|(_, row)| ExperienceBonus {
                stat: row.s("stat").to_string(),
                growth_rate: num(row.s("growth_rate")),
                growth_scalar: num(row.s("growth_scalar")),
            })
            .collect(),
        rank_bonuses: rank_bonus_rows
            .entries()
            .map(|(_, row)| RankBonus {
                rank: num(row.s("xp_level")),
                fatigue_modifier: num(row.s("fatigue")),
                multiplayer_fixed_cost: num(row.s("mp_fixed_cost")),
                multiplayer_cost_multiplier: one_if_zero(row.s("mp_experience_cost_multiplier")),
            })
            .collect(),
        fatigue_effects: JsObject(Vec::new()),
        fatigue_morale: JsObject(Vec::new()),
        size_scaling: size_scaling_rows
            .iter()
            .map(|(_, row)| SizeScaling {
                stat: row.s("stat").to_string(),
                size: row.s("size").to_string(),
                single_entity_value: one_if_zero(row.s("single_entity_value")),
                multi_entity_value: one_if_zero(row.s("multi_entity_value")),
            })
            .collect(),
        stat_icon_paths: JsObject(
            ability_tables
                .ui_unit_stats
                .entries()
                .map(|(_, row)| (row.s("key").to_string(), normalize_ui_path(row.s("icon"))))
                .filter(|(key, path)| used_stat_icon_keys.contains(key.as_str()) && !path.is_empty())
                .collect(),
        ),
    };
    for row in raw.rows("unit_fatigue_effects_tables") {
        let level = row.s("fatigue_level");
        let at = match constants.fatigue_effects.0.iter().position(|(k, _)| k == level) {
            Some(at) => at,
            None => {
                constants.fatigue_effects.0.push((level.to_string(), JsObject(Vec::new())));
                constants.fatigue_effects.0.len() - 1
            }
        };
        put(&mut constants.fatigue_effects.0[at].1 .0, row.s("stat"), num(row.s("value")));
    }
    let morale_by_key = Index::new(raw, "_kv_morale_tables", "key");
    for fatigue in FATIGUE_LEVELS {
        let morale_key = format!("ume_concerned_{}", fatigue.replace("threshold_", ""));
        put(&mut constants.fatigue_morale.0, fatigue, Num(rn(morale_by_key.get(&morale_key), "value")));
    }

    // Normalize and sort once; each unit selects its own faction/subculture subset below.
    let mut prepared_faction_colours: Vec<(String, String, String, String, String)> = factions
        .entries()
        .filter_map(|(faction, row)| {
            let primary = faction_uniform_colour(row, "uniform_colour_primary")?;
            let secondary = faction_uniform_colour(row, "uniform_colour_secondary")?;
            let tertiary = faction_uniform_colour(row, "uniform_colour_tertiary")?;
            Some((faction.to_string(), row.s("subculture").to_string(), primary, secondary, tertiary))
        })
        .collect();
    prepared_faction_colours.sort_by(|a, b| compare(&a.0, &b.0));
    // One list per distinct subset (its positions in `prepared_faction_colours`), shared by the units that show it.
    let mut faction_colour_lists: HashMap<Vec<usize>, Arc<Vec<FactionColour>>> = HashMap::new();

    let mut mount_name_by_unit: HashMap<String, String> = HashMap::new();
    let mut mount_base_unit_by_unit: HashMap<String, String> = HashMap::new();
    for mounted_unit in &custom_battle_mounts.order {
        for row in custom_battle_mounts.get(mounted_unit) {
            let base_unit = row.s("base_unit");
            if base_unit.is_empty() {
                continue;
            }
            mount_base_unit_by_unit.entry(mounted_unit.to_string()).or_insert_with(|| base_unit.to_string());
            let Some(localized) = get(&format!("units_custom_battle_mounts_mount_name_{base_unit}{mounted_unit}"))
                .filter(|t| !t.is_empty())
            else {
                continue;
            };
            let mount_name = resolve_game_text(&localized, get);
            if !mount_name.is_empty() {
                mount_name_by_unit.insert(mounted_unit.to_string(), mount_name);
            }
        }
    }

    let mut units: Vec<UnitModel> = Vec::new();
    let mut unit_index: HashMap<String, usize> = HashMap::new();
    let mut icon_paths: Vec<Vec<String>> = Vec::new();
    let mut subculture_to_units: Vec<(String, Vec<String>)> = Vec::new();
    let mut ui_group_key_by_unit: HashMap<String, String> = HashMap::new();
    let mut ui_group_keys: Vec<String> = Vec::new();

    let main_units = Index::new(raw, "main_units_tables", "unit");
    for (key, main) in main_units.entries() {
        let land_unit_key = main.s("land_unit");
        let Some(land) = land_units.get(land_unit_key) else { continue };
        let Some(base_entity) = to_entity(entities.get(land.s("man_entity"))) else { continue };
        let mount = mounts.get(land.s("mount"));
        let engine = engines.get(land.s("engine"));
        let articulated_vehicle = articulated.get(land.s("articulated_record"));
        let mount_entity = to_entity(entities.get(rs(mount, "entity")));
        let engine_entity = to_entity(entities.get(rs(engine, "battle_entity")));
        let articulated_entity = to_entity(entities.get(rs(articulated_vehicle, "articulated_entity")));

        let direct_ability_keys: Vec<String> =
            direct_abilities.get(land_unit_key).iter().map(|r| r.s("ability").to_string()).collect();
        let mut spell_group_rows: Vec<Row<'_>> = ability_groups_by_unit.get(land_unit_key).to_vec();
        if key != land_unit_key {
            spell_group_rows.extend_from_slice(ability_groups_by_unit.get(key));
        }
        let spell_ability_keys: Vec<String> = spell_group_rows
            .iter()
            .flat_map(|r| abilities_by_group.get(r.s("ability_group")))
            .map(|r| r.s("unit_special_abilities").to_string())
            .collect();
        let mut unit_abilities: Vec<Ability> = dedupe(direct_ability_keys.into_iter().chain(spell_ability_keys.iter().cloned()))
            .into_iter()
            .filter_map(|ability_key| {
                let is_spell = spell_ability_keys.contains(&ability_key);
                ability_tables.get(&ability_key, is_spell, get)
            })
            .collect();
        unit_abilities.sort_by(|a, b| {
            compare(&a.tooltip.name, &b.tooltip.name).then_with(|| compare(&a.key, &b.key))
        });
        let mut unit_attributes: Vec<Attribute> = attributes_by_group
            .get(land.s("attribute_group"))
            .iter()
            .map(|row| {
                let attribute_key = row.s("attribute");
                let (name, description) = split_attribute_text(
                    &loc_or(get, &format!("unit_attributes_bullet_text_{attribute_key}"), ""),
                    attribute_key,
                    get,
                );
                Attribute { key: attribute_key.to_string(), name, description, icon_path: normalize_icon_path(attribute_key) }
            })
            .collect();
        unit_attributes.sort_by(|a, b| compare(&a.name, &b.name).then_with(|| compare(&a.key, &b.key)));

        let variant_rows: Vec<Row<'_>> = unit_variants.get(land_unit_key).iter().rev().copied().collect();
        let variant = variant_rows.iter().find(|r| r.s("faction").is_empty()).or(variant_rows.first()).copied();
        let variant_name = rs(variant, "variant");
        let variant_definition = variants.get(variant_name);
        let unit_card_name = non_empty(rs(variant, "unit_card")).unwrap_or_else(|| key.to_string());
        let variant_mesh_path = non_empty(&to_variant_mesh_definition_path(rs(variant_definition, "variant_filename")));
        let unit_permissions = permissions.get(key);
        let general_portrait =
            unit_permissions.iter().rev().map(|p| p.s("general_portrait")).find(|p| !p.is_empty());
        let unit_card_path = match general_portrait {
            Some(portrait) => lower(&portrait.replace('/', "\\")).replace("portholes", "units"),
            None => lower(&format!("ui\\units\\icons\\{unit_card_name}.png")),
        };

        let engine_missile_key = rs(engine, "missile_weapon");
        let land_missile_key = land.s("primary_missile_weapon");
        let mut missile_keys: Vec<&str> = Vec::new();
        for candidate in [engine_missile_key, land_missile_key] {
            if !candidate.is_empty() && !missile_keys.contains(&candidate) {
                missile_keys.push(candidate);
            }
        }
        let missile_candidates: Vec<MissileWeapon> = missile_keys
            .into_iter()
            .filter_map(|k| build_missile_weapon(k, &missile_weapons, &projectiles, &explosions))
            .collect();
        let primary_missile_weapon = missile_candidates.iter().find(|c| !c.use_secondary_ammo_pool).cloned();
        let secondary_missile_weapon = missile_candidates.iter().find(|c| c.use_secondary_ammo_pool).cloned();

        let resolve_part_path = |filename: &str| non_empty(&to_variant_mesh_definition_path(filename));
        let part_scale = |row: Option<Row<'_>>| {
            let scale = rn(row, "scale");
            (scale > 0.0 && scale != 1.0).then_some(Num(scale))
        };
        let mount_variant = variants.get(rs(mount, "variant"));
        let mount_path = if mount.is_some() { resolve_part_path(rs(mount_variant, "variant_filename")) } else { None };
        let engine_variant = engine.and_then(|e| variants.get(e.s("variant")));
        let engine_model_key = rs(engine, "model");
        let engine_path = engine.and_then(|_| {
            resolve_part_path(rs(engine_variant, "variant_filename"))
                .or_else(|| animated_lod_models.get(&lower(engine_model_key)).map(|(f, _)| f.clone()))
                .or_else(|| resolve_part_path(engine_model_key))
        });
        // Hidden mounts (e.g. the Iron Daemon's chd_hidden_mount_locomotive) point at dummy_variant; that is no mount.
        let has_mount_part = mount_path
            .as_deref()
            .is_some_and(|p| Some(p) != variant_mesh_path.as_deref() && !is_placeholder_vmd(p));
        // Seat crews come from battle personalities, one per attachment point on the engine, or on the mount for
        // ridden monsters without an engine (e.g. Thundertusk).
        let mut engine_riders: Vec<EngineRider> = Vec::new();
        if engine.is_some() || mount.is_some() {
            for row in personality_junctions.get(land_unit_key) {
                let personality = personalities.get(row.s("battle_personality"));
                let rider_path = resolve_part_path(rs(variants.get(rs(personality, "variant")), "variant_filename"));
                let attachment_point = js_trim(row.s("riders_attachment_point"));
                let animation_table = non_empty(js_trim(rs(personality, "man_animations_table")));
                // Prop "riders" such as the magma cannon smokestack use an empty placeholder VMD; skip them.
                let Some(rider_path) = rider_path.filter(|p| !is_placeholder_vmd(p)) else { continue };
                if !attachment_point.is_empty() {
                    engine_riders.push(EngineRider {
                        attachment_point: attachment_point.to_string(),
                        variant_mesh_path: rider_path,
                        animation_table,
                    });
                }
            }
        }
        // Seat crew replaces the land unit's man model; the mount is then a draught animal, not ridden.
        let has_seat_crew = !engine_riders.is_empty();
        let is_ridden = has_mount_part && !has_seat_crew;
        // Units like the Skullcannon use a placeholder man VMD; their visuals live on the mount/engine.
        let own_mesh_path = variant_mesh_path.clone().filter(|p| !is_placeholder_vmd(p));
        let crew_path: Option<String> = engine_riders.first().map(|r| r.variant_mesh_path.clone()).or_else(|| own_mesh_path.clone());
        let riders_or_none = |riders: &[EngineRider]| (!riders.is_empty()).then(|| riders.to_vec());
        let mut visual_parts: Vec<VisualPart> = Vec::new();
        if let Some(crew_path) = &crew_path {
            visual_parts.push(VisualPart {
                role: if is_ridden { "rider" } else { "crew" }.into(),
                label: if is_ridden { "Rider" } else { "Crew" }.into(),
                variant_mesh_path: crew_path.clone(),
                scale: if Some(crew_path) == variant_mesh_path.as_ref() { part_scale(variant_definition) } else { None },
                count: Some(if has_seat_crew { Num(engine_riders.len() as f64) } else { Num(rn(Some(main), "num_men").max(1.0)) }),
                animation_table: engine_riders
                    .first()
                    .and_then(|r| r.animation_table.clone())
                    .or_else(|| non_empty(js_trim(land.s("man_animation")))),
                rider_attachment_point: None,
                draught_attachment_point: None,
                engine_riders: None,
                tech_anim_paths: None,
            });
        }
        if let (true, Some(mount_path)) = (has_mount_part, &mount_path) {
            let (riders, anims) = if engine.is_none() {
                (riders_or_none(&engine_riders), tech_anim_paths(mount_path, rs(mount_variant, "tech_folder")))
            } else {
                (None, None)
            };
            visual_parts.push(VisualPart {
                role: "mount".into(),
                label: "Mount".into(),
                variant_mesh_path: mount_path.clone(),
                scale: part_scale(mount_variant),
                count: Some(Num(rn(Some(land), "num_mounts").max(1.0))),
                animation_table: non_empty(js_trim(rs(mount, "animation"))),
                rider_attachment_point: None,
                draught_attachment_point: None,
                engine_riders: riders,
                tech_anim_paths: anims,
            });
        }
        if let Some(engine_path) = &engine_path {
            if Some(engine_path) != crew_path.as_ref() && Some(engine_path) != mount_path.as_ref() {
                visual_parts.push(VisualPart {
                    role: "engine".into(),
                    label: "Engine".into(),
                    variant_mesh_path: engine_path.clone(),
                    scale: part_scale(engine_variant),
                    count: None,
                    animation_table: non_empty(js_trim(rs(engine, "gun_animation_table"))),
                    rider_attachment_point: non_empty(js_trim(rs(engine, "rider_attachment_point"))),
                    draught_attachment_point: non_empty(js_trim(rs(engine, "draught_attachment_point"))),
                    engine_riders: riders_or_none(&engine_riders),
                    tech_anim_paths: tech_anim_paths(engine_path, rs(engine, "tech_folder")),
                });
            }
        }

        // The painter context: only kept when the unit has its own mesh.
        let painter_variant_context = match (&own_mesh_path, variant, variant_definition) {
            (Some(_), Some(variant), Some(definition)) if !variant_name.is_empty() => {
                let available_factions: Vec<String> = {
                    let mut factions_list = dedupe(
                        unit_permissions
                            .iter()
                            .map(|p| p.s("faction").to_string())
                            .chain(variant_rows.iter().map(|r| r.s("faction").to_string()))
                            .filter(|f| !f.is_empty()),
                    );
                    factions_list.sort_by(|a, b| compare(a, b));
                    factions_list
                };
                let variant_colour_rows = unit_variant_colours.get(land_unit_key);
                let preview_subcultures: HashSet<&str> = available_factions
                    .iter()
                    .map(|f| rs(factions.get(f), "subculture"))
                    .chain(variant_colour_rows.iter().map(|r| r.s("subculture")))
                    .filter(|s| !s.is_empty())
                    .collect();
                let shown: Vec<usize> = prepared_faction_colours
                    .iter()
                    .enumerate()
                    .filter(|(_, (faction, subculture, ..))| {
                        preview_subcultures.is_empty()
                            || preview_subcultures.contains(subculture.as_str())
                            || available_factions.contains(faction)
                    })
                    .map(|(at, _)| at)
                    .collect();
                let faction_colours = (!shown.is_empty()).then(|| {
                    if let Some(list) = faction_colour_lists.get(&shown) {
                        return list.clone();
                    }
                    let list: Vec<FactionColour> = shown
                        .iter()
                        .map(|&at| {
                            let (faction, subculture, primary, secondary, tertiary) = &prepared_faction_colours[at];
                            FactionColour {
                                faction: faction.clone(),
                                subculture: subculture.clone(),
                                primary: primary.clone(),
                                secondary: secondary.clone(),
                                tertiary: tertiary.clone(),
                            }
                        })
                        .collect();
                    let list = Arc::new(list);
                    faction_colour_lists.insert(shown, list.clone());
                    list
                });
                let variant_colours: Vec<VariantColour> = variant_colour_rows
                    .iter()
                    .filter_map(|row| {
                        Some(VariantColour {
                            faction: row.s("faction").to_string(),
                            subculture: row.s("subculture").to_string(),
                            soldier_type: row.s("soldier_type").to_string(),
                            primary: unit_variant_colour(*row, "primary")?,
                            secondary: unit_variant_colour(*row, "secondary")?,
                            tertiary: unit_variant_colour(*row, "tertiary")?,
                        })
                    })
                    .collect();
                Some(PainterVariantContext {
                    unit_key: land_unit_key.to_string(),
                    faction: variant.s("faction").to_string(),
                    variant_name: variant_name.to_string(),
                    unit_variant_name: variant.s("name").to_string(),
                    unit_card: variant.s("unit_card").to_string(),
                    variant_details: VariantDetails {
                        tech_folder: definition.s("tech_folder").to_string(),
                        variant_filename: definition.s("variant_filename").to_string(),
                        low_poly_filename: definition.s("low_poly_filename").to_string(),
                        mount_scale: definition.s("mount_scale").to_string(),
                        scale: definition.s("scale").to_string(),
                        scale_variation: definition.s("scale_variation").to_string(),
                        super_low_poly_filename: definition.s("super_low_poly_filename").to_string(),
                    },
                    available_factions,
                    faction_colours,
                    unit_variant_colours: (!variant_colours.is_empty()).then_some(variant_colours),
                })
            }
            _ => None,
        };

        let shield = shields.get(land.s("shield"));
        let shield_block = match shield.and_then(|s| s.get("missile_block_chance")) {
            Some(v) => as_number(v),
            None => as_number(shield.and_then(|s| s.get("parry_chance")).unwrap_or("")),
        };
        let ground_group = land.s("ground_stat_effect_group");
        let model = UnitModel {
            key: key.to_string(),
            land_unit_key: land_unit_key.to_string(),
            name: loc_text(get, &format!("land_units_onscreen_name_{land_unit_key}"), key),
            mount_name: mount_name_by_unit.get(key).cloned(),
            mount_base_unit: mount_base_unit_by_unit.get(key).cloned(),
            caste: main.s("caste").to_string(),
            category: land.s("category").to_string(),
            num_men: num(main.s("num_men")),
            multiplayer_cost: num(main.s("multiplayer_cost")),
            recruitment_cost: num(main.s("recruitment_cost")),
            upkeep_cost: num(main.s("upkeep_cost")),
            barrier_health: num(main.s("barrier_health")),
            is_renown: as_bool(main.s("is_renown")),
            is_high_threat: as_bool(main.s("is_high_threat")),
            can_siege: as_bool(main.s("can_siege")),
            can_skirmish: as_bool(land.s("can_skirmish")),
            accuracy: num(land.s("accuracy")),
            armour: Num(rn(armour.get(land.s("armour")), "armour_value")),
            shield_block: Num(shield_block),
            charge_bonus: num(land.s("charge_bonus")),
            melee_attack: num(land.s("melee_attack")),
            melee_defence: num(land.s("melee_defence")),
            leadership: num(land.s("morale")),
            bonus_hit_points: num(land.s("bonus_hit_points")),
            num_mounts: num(land.s("num_mounts")),
            num_engines: num(land.s("num_engines")),
            reload: num(land.s("reload")),
            primary_ammo: num(land.s("primary_ammo")),
            secondary_ammo: num(land.s("secondary_ammo")),
            fire_resistance: num(land.s("damage_mod_flame")),
            magic_resistance: num(land.s("damage_mod_magic")),
            physical_resistance: num(land.s("damage_mod_physical")),
            missile_resistance: num(land.s("damage_mod_missile")),
            ward_save: num(land.s("damage_mod_all")),
            ground_stat_effect_group: ground_group.to_string(),
            ground_stat_effects: ground_effects_by_group
                .get(ground_group)
                .iter()
                .map(|row| GroundEffect {
                    ground_type: loc_text(
                        get,
                        &format!("ground_types_onscreen_name_{}", row.s("ground_type")),
                        row.s("ground_type"),
                    ),
                    stat: loc_text(
                        get,
                        &format!("unit_stat_localisations_onscreen_name_{}", row.s("affected_stat")),
                        row.s("affected_stat"),
                    ),
                    multiplier: num(row.s("multiplier")),
                })
                .collect(),
            base_entity,
            mount_entity,
            engine_entity,
            articulated_entity,
            melee_weapon: to_melee_weapon(melee_weapons.get(land.s("primary_melee_weapon"))),
            primary_missile_weapon,
            secondary_missile_weapon,
            unit_card_path,
            variant_mesh_path: own_mesh_path.clone().or_else(|| visual_parts.first().map(|p| p.variant_mesh_path.clone())),
            visual_parts,
            // Faction-variant saving targets the unit's own VMD; without one, painting edits the part's source VMD.
            painter_variant_context: if own_mesh_path.is_some() { painter_variant_context } else { None },
            attributes: unit_attributes,
            abilities: unit_abilities,
        };
        icon_paths.push(dedupe(
            model
                .abilities
                .iter()
                .filter_map(|a| a.tooltip.icon_path.clone())
                .chain(model.attributes.iter().filter_map(|a| a.icon_path.clone())),
        ));

        let parent_group_key = rs(ui_unit_groupings.get(main.s("ui_unit_group_land")), "parent_group");
        let group_key = ui_group_key(&model.caste, parent_group_key, &ui_unit_group_parents);
        if !ui_group_keys.contains(&group_key) {
            ui_group_keys.push(group_key.clone());
        }
        ui_group_key_by_unit.insert(key.to_string(), group_key);

        let mut subcultures: Vec<String> = Vec::new();
        for permission in unit_permissions {
            let subculture = rs(factions.get(permission.s("faction")), "subculture");
            if !subculture.is_empty() && !subcultures.iter().any(|s| s == subculture) {
                subcultures.push(subculture.to_string());
            }
        }
        if subcultures.is_empty() {
            subcultures.push(UNASSIGNED.to_string());
        }
        for subculture in subcultures {
            match subculture_to_units.iter_mut().find(|(k, _)| *k == subculture) {
                Some((_, unit_keys)) => {
                    if !unit_keys.iter().any(|u| u == key) {
                        unit_keys.push(key.to_string());
                    }
                }
                None => subculture_to_units.push((subculture, vec![key.to_string()])),
            }
        }
        unit_index.insert(key.to_string(), units.len());
        units.push(model);
    }

    let mut unit_groups: Vec<UiGroup> = ui_group_keys
        .iter()
        .map(|key| UiGroup {
            key: key.clone(),
            name: if key == EXTENDED_ROSTER_GROUP_KEY && !ui_unit_group_parents.has(key) {
                "Extended Roster".to_string()
            } else {
                loc_text(get, &format!("ui_unit_group_parents_onscreen_name_{key}"), key)
            },
            order: Num(rn(ui_unit_group_parents.get(key), "order")),
        })
        .collect();
    let fallback_rank = |key: &str| UI_UNIT_GROUP_FALLBACK_ORDER.iter().position(|k| *k == key).unwrap_or(UI_UNIT_GROUP_FALLBACK_ORDER.len());
    unit_groups.sort_by(|a, b| {
        let extended = |g: &UiGroup| u8::from(g.key == EXTENDED_ROSTER_GROUP_KEY);
        extended(a)
            .cmp(&extended(b))
            .then_with(|| number_ordering(a.order.0, b.order.0))
            .then_with(|| fallback_rank(&a.key).cmp(&fallback_rank(&b.key)))
            .then_with(|| compare(&a.name, &b.name))
    });

    // Every subculture a unit belongs to, in the order the subcultures were first seen.
    let mut subcultures_of_unit: HashMap<&str, Vec<String>> = HashMap::new();
    for (subculture, unit_keys) in &subculture_to_units {
        for unit_key in unit_keys {
            subcultures_of_unit.entry(unit_key.as_str()).or_default().push(subculture.clone());
        }
    }
    let mut groups: Vec<CatalogGroup> = subculture_to_units
        .iter()
        .map(|(key, unit_keys)| {
            let mut group_units: Vec<CatalogUnit> = unit_keys
                .iter()
                .filter_map(|k| unit_index.get(k).map(|&i| &units[i]))
                .map(|unit| CatalogUnit {
                    key: unit.key.clone(),
                    name: unit.name.clone(),
                    mount_name: unit.mount_name.clone(),
                    category: unit.category.clone(),
                    caste: unit.caste.clone(),
                    subculture_keys: subcultures_of_unit.get(unit.key.as_str()).cloned().unwrap_or_default(),
                    ui_group_key: ui_group_key_by_unit.get(&unit.key).cloned().unwrap_or_else(|| EXTENDED_ROSTER_GROUP_KEY.into()),
                    unit_card_path: Some(unit.unit_card_path.clone()),
                    variant_mesh_path: unit.variant_mesh_path.clone(),
                    origin_pack_path: origins.get(&unit.key).cloned(),
                    added_by: None,
                    modified_by: Vec::new(),
                })
                .collect();
            group_units.sort_by(|a, b| {
                caste_sort_order(&a.caste)
                    .cmp(&caste_sort_order(&b.caste))
                    .then_with(|| compare(&a.name, &b.name))
                    .then_with(|| compare(&a.key, &b.key))
            });
            CatalogGroup {
                key: key.clone(),
                name: if key == UNASSIGNED { "Unassigned".to_string() } else { loc_text(get, &format!("cultures_subcultures_name_{key}"), key) },
                units: group_units,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        if a.key == UNASSIGNED {
            Ordering::Greater
        } else if b.key == UNASSIGNED {
            Ordering::Less
        } else {
            compare(&a.name, &b.name)
        }
    });

    let is_lord = |unit_key: &str| {
        unit_index.get(unit_key).is_some_and(|&i| lower(&units[i].caste) == "lord")
    };
    let mut lord_options: Vec<LordOption> = Vec::new();
    let mut agent_subtype_units: Vec<(String, AgentSubtypeUnit)> = Vec::new();
    for (subtype, row) in agent_subtypes.entries() {
        let base_associated_unit = row.s("associated_unit_override");
        let override_rows = agent_subtype_overrides.get(subtype);
        let mut by_subculture: Vec<(String, String)> = Vec::new();
        for over in override_rows {
            let (subculture, associated) = (over.s("subculture"), over.s("associated_unit_override"));
            if !subculture.is_empty() && !associated.is_empty() && is_lord(associated) {
                put(&mut by_subculture, subculture, associated.to_string());
            }
        }
        {
            let mut any_by_subculture: Vec<(String, String)> = Vec::new();
            for over in override_rows {
                let (subculture, unit_key) = (over.s("subculture"), over.s("associated_unit_override"));
                if !subculture.is_empty() && !unit_key.is_empty() && unit_index.contains_key(unit_key) {
                    put(&mut any_by_subculture, subculture, unit_key.to_string());
                }
            }
            let any_unit = if unit_index.contains_key(base_associated_unit) {
                Some(base_associated_unit.to_string())
            } else {
                any_by_subculture.first().map(|(_, u)| u.clone())
            };
            if let Some(any_unit) = any_unit {
                put(
                    &mut agent_subtype_units,
                    &lower(subtype),
                    AgentSubtypeUnit {
                        associated_unit: any_unit,
                        associated_unit_by_subculture: (!any_by_subculture.is_empty()).then(|| JsObject(any_by_subculture)),
                    },
                );
            }
        }
        let associated_units: Vec<&str> = std::iter::once(base_associated_unit)
            .chain(by_subculture.iter().map(|(_, u)| u.as_str()))
            .filter(|u| !u.is_empty())
            .collect();
        let Some(associated_unit) = associated_units.iter().find(|u| is_lord(u)) else { continue };
        let subculture_keys = dedupe(by_subculture.iter().map(|(s, _)| s.clone()).chain(
            subculture_to_units
                .iter()
                .filter(|(_, keys)| associated_units.iter().any(|u| keys.iter().any(|k| k == u)))
                .map(|(s, _)| s.clone()),
        ));
        let name = {
            let override_text = get(&format!("agent_subtypes_onscreen_name_override_{subtype}")).filter(|t| !t.is_empty());
            let text = override_text.or_else(|| get(&format!("agent_subtypes_onscreen_name_{subtype}")).filter(|t| !t.is_empty()));
            resolve_game_text(text.as_deref().unwrap_or(subtype), get)
        };
        lord_options.push(LordOption {
            subtype: subtype.to_string(),
            name,
            associated_unit: (*associated_unit).to_string(),
            subculture_keys,
            associated_unit_by_subculture: (!by_subculture.is_empty()).then(|| JsObject(by_subculture.clone())),
        });
    }
    lord_options.sort_by(|a, b| compare(&a.name, &b.name).then_with(|| compare(&a.subtype, &b.subtype)));

    Built {
        groups,
        unit_groups,
        units,
        unit_index,
        constants,
        icon_paths,
        lord_options,
        agent_subtype_units: JsObject(agent_subtype_units),
        character_experience: character_experience(raw),
    }
}
