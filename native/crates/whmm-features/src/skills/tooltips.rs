//! `buildAbilityTooltipDataForEffects` (`src/abilityTooltips.ts`) and its helpers: the ability cards the skill tooltip
//! (and the ancillary tooltip) shows for the effects that enable unit abilities. Serialises with the exact key order
//! of the TypeScript objects and omits `undefined` fields.
use super::abilities::{AbilityEnableMapping, AbilityTables, UnitSpecialAbility};
use super::{js_num, js_round, opt_js_num, JsObject};
use crate::effects::{strip_loc_img_tags, GetLoc};
use crate::visuals::resolve_text_replacements;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use whmm_core::js::{js_trim, number_to_string};

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExplosionData {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub total_damage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub ap_damage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub ap_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub radius: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VortexData {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub dps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub ap_dps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub ap_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub radius: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub movement_speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub num_vortexes: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectileData {
    pub key: String,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub total_damage: f64,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub ap_damage: f64,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub ap_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub num_projectiles: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explosion: Option<ExplosionData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawned_vortex: Option<VortexData>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DirectDamageData {
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub dps_min: f64,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub dps_max: f64,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AdditionalUiEffectData {
    pub key: String,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub sort_order: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_state: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BonusData {
    pub key: String,
    pub compare_key: String,
    pub label: String,
    pub value_text: String,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub numeric_value: f64,
    pub value_suffix: String,
    pub is_positive: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AbilityStats {
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub range: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub cooldown: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub duration: Option<f64>,
    /// `Infinity` (an effect range below 0) is written as `null`, what `JSON.stringify` does.
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub effect_range: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub wom_cost: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub miscast_chance: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", serialize_with = "opt_js_num")]
    #[specta(type = Option<f64>)]
    pub min_range: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lore_icon_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_icon_path: Option<String>,
    pub stats: AbilityStats,
    pub bonuses: Vec<BonusData>,
    pub additional_ui_effects: Vec<AdditionalUiEffectData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projectile: Option<ProjectileData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vortex: Option<VortexData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub affected_units_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_if_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_damage: Option<DirectDamageData>,
}

/// The result of [`build_ability_tooltips`].
#[derive(Debug, Clone, Default)]
pub struct AbilityTooltips {
    pub ability_tooltips_by_key: Vec<(String, AbilityTooltip)>,
    pub reduced_effect_to_unit_ability_enables: Vec<(String, Vec<AbilityEnableMapping>)>,
    pub icon_paths_to_load: Vec<String>,
}

impl AbilityTooltips {
    pub fn tooltips_object(&self) -> JsObject<&AbilityTooltip> {
        JsObject(
            self.ability_tooltips_by_key
                .iter()
                .map(|(k, v)| (k.clone(), v))
                .collect(),
        )
    }
    pub fn enables_object(&self) -> JsObject<&Vec<AbilityEnableMapping>> {
        JsObject(
            self.reduced_effect_to_unit_ability_enables
                .iter()
                .map(|(k, v)| (k.clone(), v))
                .collect(),
        )
    }
}

fn positive(value: f64) -> Option<f64> {
    (value > 0.0).then_some(value)
}

fn to_percent(numerator: f64, denominator: f64) -> Option<f64> {
    (denominator > 0.0).then(|| js_round(numerator / denominator * 100.0))
}

/// `normalizeUiPath`.
fn normalize_ui_path(value: &str, append_png_when_missing: bool) -> Option<String> {
    let mut normalized = js_trim(value).replace('/', "\\");
    while normalized.contains("\\\\") {
        normalized = normalized.replace("\\\\", "\\");
    }
    if normalized.is_empty() {
        return None;
    }
    let lower = normalized.to_lowercase();
    let has_extension = [".png", ".jpg", ".jpeg", ".dds"]
        .iter()
        .any(|e| lower.ends_with(e));
    if append_png_when_missing && !has_extension {
        normalized.push_str(".png");
    }
    Some(normalized.to_lowercase())
}

/// `extractIconPathFromLoc`: the first `[[img:PATH]][[/img]]` (lazy, one line, case-insensitive).
fn extract_icon_path_from_loc(text: &str) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();
    let starts = |at: usize, pat: &str| {
        let p: Vec<char> = pat.chars().collect();
        lower.len() >= at + p.len() && lower[at..at + p.len()] == p[..]
    };
    let close = "]][[/img]]";
    let mut i = 0;
    while i < chars.len() {
        if starts(i, "[[img:") {
            let mut j = i + 6;
            while j < chars.len() {
                if starts(j, close) {
                    let capture: String = chars[i + 6..j].iter().collect();
                    return if capture.is_empty() {
                        None
                    } else {
                        normalize_ui_path(&capture, true)
                    };
                }
                if matches!(chars[j], '\n' | '\r' | '\u{2028}' | '\u{2029}') {
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    None
}

/// `localize`.
fn localize(loc_id: &str, get: GetLoc<'_>, fallback: &str) -> String {
    let Some(loc) = get(loc_id).filter(|l| !l.is_empty()) else {
        return fallback.to_string();
    };
    let mut text = match resolve_text_replacements(Some(&loc), get) {
        Some(r) if !r.is_empty() => r,
        _ => loc,
    };
    let stripped = strip_loc_img_tags(&text);
    if !stripped.is_empty() {
        text = stripped;
    }
    text
}

fn select_lore_group_key<'a>(group_keys: &'a [String], tables: &AbilityTables) -> Option<&'a str> {
    group_keys
        .iter()
        .find(|k| {
            tables
                .special_ability_groups_by_key
                .get(k)
                .is_some_and(|g| !g.is_composite)
        })
        .or_else(|| {
            group_keys
                .iter()
                .find(|k| k.to_lowercase().contains("lore"))
        })
        .or_else(|| group_keys.first())
        .map(String::as_str)
}

fn is_overcast_enable(bonus_value_id: &str) -> bool {
    bonus_value_id.to_lowercase().starts_with("enable_over")
}

/// `getBonusValuePresentation`: `(valueText, numericValue, valueSuffix)`.
fn bonus_value_presentation(how: &str, value: f64, key: &str) -> (String, f64, &'static str) {
    let is_integer = |v: f64| v.is_finite() && v.fract() == 0.0;
    let sign = |v: f64| if v > 0.0 { "+" } else { "" };
    if how == "mult" {
        let raw = (value - 1.0) * 100.0;
        let delta = if is_integer(raw) {
            raw
        } else {
            js_round(raw * 100.0) / 100.0
        };
        return (
            format!("{}{}%", sign(delta), number_to_string(delta)),
            delta,
            "%",
        );
    }
    let rounded = if is_integer(value) {
        value
    } else {
        js_round(value * 100.0) / 100.0
    };
    if key.starts_with("scalar_") {
        return (
            format!("{}{}%", sign(rounded), number_to_string(rounded)),
            rounded,
            "%",
        );
    }
    (
        format!("{}{}", sign(rounded), number_to_string(rounded)),
        rounded,
        "",
    )
}

fn affected_units_text(
    ability: &UnitSpecialAbility,
    tables: &AbilityTables,
    phase_ids: &[String],
) -> Option<String> {
    let explicit = ability.target_friends
        || ability.target_enemies
        || ability.target_self
        || ability.affect_self
        || ability.num_effected_friendly_units != 0.0
        || ability.num_effected_enemy_units != 0.0;
    let phases: Vec<_> = phase_ids
        .iter()
        .filter_map(|id| tables.phases_by_id.get(id))
        .collect();
    let allies_from_phase = phases.iter().any(|p| p.affects_allies);
    let enemies_from_phase = phases.iter().any(|p| p.affects_enemies);
    let allies = ability.target_friends
        || ability.num_effected_friendly_units != 0.0
        || (!explicit && allies_from_phase);
    let enemies = ability.target_enemies
        || ability.num_effected_enemy_units != 0.0
        || (!explicit && enemies_from_phase);
    if !allies && !enemies {
        return None;
    }
    let group = if allies && enemies {
        "all units"
    } else if allies {
        "allies"
    } else {
        "enemies"
    };
    let count = if enemies && !allies {
        ability.num_effected_enemy_units
    } else {
        ability.num_effected_friendly_units
    };
    let scope = if count < 0.0 {
        "range(all)".to_string()
    } else {
        format!("range({})", number_to_string(count))
    };
    Some(format!("Affects {group} in {scope}"))
}

fn enabled_if_text(ability_key: &str, tables: &AbilityTables, get: GetLoc<'_>) -> Option<String> {
    let flags = tables.ability_to_auto_deactivate_flags.get(ability_key)?;
    if flags.is_empty() {
        return None;
    }
    let mut texts: Vec<String> = Vec::new();
    for flag in flags {
        let mut text = localize(
            &format!("special_ability_invalid_usage_flags_alt_description_{flag}"),
            get,
            "",
        );
        if text.is_empty() {
            text = localize(
                &format!("special_ability_invalid_usage_flags_flag_description_{flag}"),
                get,
                "",
            );
        }
        if !text.is_empty() && !texts.contains(&text) {
            texts.push(text);
        }
    }
    (!texts.is_empty()).then(|| texts.join(", "))
}

fn vortex_data(tables: &AbilityTables, key: &str) -> Option<VortexData> {
    let vortex = tables.vortexes_by_key.get(key)?;
    let total = vortex.damage + vortex.damage_ap;
    Some(VortexData {
        key: vortex.key.clone(),
        dps: positive(total),
        ap_dps: positive(vortex.damage_ap),
        ap_pct: to_percent(vortex.damage_ap, total),
        duration: positive(vortex.duration),
        radius: positive(if vortex.goal_radius != 0.0 {
            vortex.goal_radius
        } else {
            vortex.start_radius
        }),
        movement_speed: positive(vortex.movement_speed),
        num_vortexes: positive(vortex.num_vortexes),
    })
}

fn projectile_data(
    tables: &AbilityTables,
    key: &str,
    num_projectiles_override: Option<f64>,
) -> Option<ProjectileData> {
    let projectile = tables.projectiles_by_key.get(key)?;
    let total = projectile.damage + projectile.ap_damage;
    let mut data = ProjectileData {
        key: projectile.key.clone(),
        total_damage: total,
        ap_damage: projectile.ap_damage,
        ap_pct: to_percent(projectile.ap_damage, total),
        num_projectiles: positive(num_projectiles_override.unwrap_or(projectile.projectile_number)),
        explosion: None,
        spawned_vortex: None,
    };
    if let Some(explosion) = projectile
        .explosion_type
        .as_deref()
        .and_then(|k| tables.explosions_by_key.get(k))
    {
        let total = explosion.detonation_damage + explosion.detonation_damage_ap;
        data.explosion = Some(ExplosionData {
            key: explosion.key.clone(),
            total_damage: positive(total),
            ap_damage: positive(explosion.detonation_damage_ap),
            ap_pct: to_percent(explosion.detonation_damage_ap, total),
            radius: positive(explosion.detonation_radius),
            duration: positive(explosion.detonation_duration),
        });
    }
    if let Some(vortex) = projectile.spawned_vortex.as_deref() {
        data.spawned_vortex = vortex_data(tables, vortex);
    }
    Some(data)
}

/// `buildAbilityTooltipDataForEffects`. `keep` filters the enable mappings (the ancillary tooltip only wants the
/// `enable*` ones; the skill tree keeps all).
pub fn build_ability_tooltips(
    effect_keys: &[String],
    tables: &AbilityTables,
    get: GetLoc<'_>,
    keep: &dyn Fn(&AbilityEnableMapping) -> bool,
) -> AbilityTooltips {
    let mut reduced: Vec<(String, Vec<AbilityEnableMapping>)> = Vec::new();
    let mut relevant: Vec<String> = Vec::new();
    let mut relevant_seen: HashSet<String> = HashSet::new();
    for effect_key in effect_keys {
        let mappings: Vec<&AbilityEnableMapping> = tables
            .effect_to_unit_ability_enables
            .get(effect_key)
            .into_iter()
            .flatten()
            .filter(|m| keep(m))
            .collect();
        if mappings.is_empty() {
            continue;
        }
        for mapping in mappings {
            let base = tables.unit_abilities_by_key.get(&mapping.unit_ability_key);
            let resolved = match base.and_then(|b| b.overpower_option.as_ref()) {
                Some(option) if is_overcast_enable(&mapping.bonus_value_id) => option.clone(),
                _ => mapping.unit_ability_key.clone(),
            };
            let slot = match reduced.iter().position(|(k, _)| k == effect_key) {
                Some(i) => &mut reduced[i].1,
                None => {
                    reduced.push((effect_key.clone(), Vec::new()));
                    &mut reduced.last_mut().expect("just pushed").1
                }
            };
            if !slot
                .iter()
                .any(|m| m.unit_ability_key == resolved && m.bonus_value_id == mapping.bonus_value_id)
            {
                slot.push(AbilityEnableMapping {
                    unit_ability_key: resolved.clone(),
                    bonus_value_id: mapping.bonus_value_id.clone(),
                });
            }
            if relevant_seen.insert(resolved.clone()) {
                relevant.push(resolved);
            }
        }
    }

    // An upgraded spell sits only in composite groups, so it also looks at the groups of the spell it upgrades.
    let mut upgrade_to_base: HashMap<&str, &str> = HashMap::new();
    for ability in tables.unit_abilities_by_key.values() {
        if let Some(option) = &ability.overpower_option {
            upgrade_to_base
                .entry(option.as_str())
                .or_insert(ability.key.as_str());
        }
    }

    let mut result = AbilityTooltips {
        reduced_effect_to_unit_ability_enables: reduced,
        ..Default::default()
    };
    let mut icon_seen: HashSet<String> = HashSet::new();
    let mut add_icon = |path: &str, out: &mut Vec<String>| {
        if icon_seen.insert(path.to_string()) {
            out.push(path.to_string());
        }
    };

    for ability_key in &relevant {
        let (Some(unit_ability), Some(special)) = (
            tables.unit_abilities_by_key.get(ability_key),
            tables.unit_special_abilities_by_key.get(ability_key),
        ) else {
            continue;
        };
        let type_loc_raw =
            get(&format!("unit_ability_types_onscreen_name_{}", unit_ability.kind)).unwrap_or_default();
        let type_icon_path = extract_icon_path_from_loc(&type_loc_raw);
        let ability_icon_path = normalize_ui_path(
            &format!("ui\\battle ui\\ability_icons\\{}", unit_ability.icon_name),
            true,
        );

        let mut group_keys: Vec<String> = tables
            .ability_to_group_keys
            .get(ability_key)
            .cloned()
            .unwrap_or_default();
        if let Some(base_groups) = upgrade_to_base
            .get(ability_key.as_str())
            .and_then(|base| tables.ability_to_group_keys.get(base))
        {
            group_keys.extend(base_groups.iter().cloned());
        }
        let lore_group_key = select_lore_group_key(&group_keys, tables);
        let lore_group_icon_path = lore_group_key
            .and_then(|k| tables.special_ability_groups_by_key.get(k))
            .and_then(|g| normalize_ui_path(&g.icon_path, true));

        for path in [&ability_icon_path, &type_icon_path, &lore_group_icon_path]
            .into_iter()
            .flatten()
        {
            add_icon(path, &mut result.icon_paths_to_load);
        }

        let stats = AbilityStats {
            range: positive(special.target_intercept_range),
            cooldown: positive(special.recharge_time),
            duration: positive(special.active_time),
            effect_range: if special.effect_range < 0.0 {
                Some(f64::INFINITY)
            } else {
                positive(special.effect_range)
            },
            wom_cost: positive(special.mana_cost),
            miscast_chance: positive(special.miscast_chance * 100.0),
            min_range: positive(special.min_range),
        };

        let mut tooltip = AbilityTooltip {
            key: ability_key.clone(),
            name: localize(
                &format!("unit_abilities_onscreen_name_{ability_key}"),
                get,
                ability_key,
            ),
            description: localize(
                &format!("unit_abilities_tooltip_text_{ability_key}"),
                get,
                "",
            ),
            source_type_name: localize(
                &format!("unit_ability_source_types_name_{}", unit_ability.source_type),
                get,
                &unit_ability.source_type,
            ),
            lore_group_name: match lore_group_key {
                Some(k) => localize(&format!("special_ability_groups_name_{k}"), get, k),
                None => String::new(),
            },
            ability_type_name: {
                let name = localize(
                    &format!("unit_ability_types_onscreen_name_{}", unit_ability.kind),
                    get,
                    &unit_ability.kind,
                );
                if name.is_empty() {
                    unit_ability.kind.clone()
                } else {
                    name
                }
            },
            overpower_option: unit_ability.overpower_option.clone(),
            icon_path: ability_icon_path,
            lore_icon_path: lore_group_icon_path,
            type_icon_path,
            stats,
            bonuses: Vec::new(),
            additional_ui_effects: Vec::new(),
            projectile: None,
            vortex: None,
            affected_units_text: None,
            enabled_if_text: None,
            direct_damage: None,
        };

        if let Some(projectile) = &special.activated_projectile {
            tooltip.projectile = projectile_data(tables, projectile, None);
        }
        if tooltip.projectile.is_none() {
            if let Some(bombardment) = special
                .bombardment
                .as_deref()
                .and_then(|k| tables.bombardments_by_key.get(k))
            {
                tooltip.projectile = projectile_data(
                    tables,
                    &bombardment.projectile_type,
                    Some(bombardment.num_projectiles),
                );
            }
        }
        if let Some(vortex) = &special.vortex {
            tooltip.vortex = vortex_data(tables, vortex);
        }

        let phase_ids: Vec<String> = tables
            .ability_to_phase_ids
            .get(ability_key)
            .cloned()
            .unwrap_or_default();
        let mut bonuses: Vec<BonusData> = Vec::new();
        for phase_id in &phase_ids {
            for effect in tables
                .phase_stat_effects_by_phase_id
                .get(phase_id)
                .into_iter()
                .flatten()
            {
                let label = localize(
                    &format!("unit_stat_localisations_onscreen_name_{}", effect.stat),
                    get,
                    &effect.stat,
                );
                let icon_path = tables
                    .ui_unit_stat_icons_by_stat
                    .get(&effect.stat)
                    .and_then(|p| normalize_ui_path(p, true));
                if let Some(path) = &icon_path {
                    add_icon(path, &mut result.icon_paths_to_load);
                }
                let (value_text, numeric_value, suffix) =
                    bonus_value_presentation(&effect.how, effect.value, &effect.stat);
                bonuses.push(BonusData {
                    key: format!("{phase_id}:{}:{}", effect.stat, effect.how),
                    compare_key: format!("{}:{}", effect.stat, effect.how),
                    label,
                    value_text,
                    numeric_value,
                    value_suffix: suffix.to_string(),
                    is_positive: (effect.how == "mult" && effect.value >= 1.0)
                        || (effect.how != "mult" && effect.value >= 0.0),
                    icon_path,
                });
            }
            if let Some(phase) = tables.phases_by_id.get(phase_id) {
                if phase.fatigue_change_ratio != 0.0 {
                    let per_second = js_round(phase.fatigue_change_ratio * 100.0);
                    let sign = if per_second > 0.0 { "+" } else { "" };
                    bonuses.push(BonusData {
                        key: format!("{phase_id}:fatigue_change_ratio"),
                        compare_key: "fatigue_change_ratio".to_string(),
                        label: localize(
                            "random_localisation_strings_string_fatigue",
                            get,
                            "Vigour per second",
                        ),
                        value_text: format!("{sign}{}%", number_to_string(per_second)),
                        numeric_value: per_second,
                        value_suffix: "%".to_string(),
                        is_positive: per_second >= 0.0,
                        icon_path: None,
                    });
                }
            }
        }
        tooltip.bonuses = bonuses;

        let kind_lower = unit_ability.kind.to_lowercase();
        let is_bombardment = special.bombardment.is_some() || kind_lower.contains("bombard");
        let is_vortex = special.vortex.is_some()
            || tooltip
                .projectile
                .as_ref()
                .is_some_and(|p| p.spawned_vortex.is_some())
            || kind_lower.contains("vortex");
        if !is_bombardment && !is_vortex {
            tooltip.affected_units_text = affected_units_text(special, tables, &phase_ids);
        }
        tooltip.enabled_if_text = enabled_if_text(ability_key, tables, get);

        let mut min_dps: Option<f64> = None;
        let mut max_dps: Option<f64> = None;
        let mut duration: Option<f64> = None;
        for phase_id in &phase_ids {
            let Some(phase) = tables.phases_by_id.get(phase_id) else {
                continue;
            };
            if phase.damage_amount <= 0.0
                || phase.max_damaged_entities <= 0.0
                || phase.hp_change_frequency <= 0.0
            {
                continue;
            }
            let current_max = (phase.damage_amount
                * phase.max_damaged_entities
                * tables.kv_direct_damage_large)
                / phase.hp_change_frequency;
            let current_min = current_max * tables.kv_direct_damage_min_unary;
            min_dps = Some(min_dps.map_or(current_min, |m| m.min(current_min)));
            max_dps = Some(max_dps.map_or(current_max, |m| m.max(current_max)));
            if phase.duration > 0.0 {
                duration = Some(duration.map_or(phase.duration, |d| d.max(phase.duration)));
            }
        }
        if let (Some(min), Some(max)) = (min_dps, max_dps) {
            let rounded_duration = duration
                .filter(|d| *d != 0.0)
                .map(|d| js_round(d * 100.0) / 100.0);
            tooltip.direct_damage = Some(DirectDamageData {
                dps_min: js_round(min),
                dps_max: js_round(max),
                duration: rounded_duration,
            });
            // `!tooltip.stats.duration && directDamageDuration`
            if tooltip.stats.duration.is_none() {
                if let Some(d) = duration.filter(|d| *d != 0.0) {
                    tooltip.stats.duration = Some(js_round(d * 100.0) / 100.0);
                }
            }
        }

        let mut effects: Vec<AdditionalUiEffectData> = tables
            .ability_to_additional_ui_effect_keys
            .get(ability_key)
            .into_iter()
            .flatten()
            .map(|effect_key| {
                let data = tables.additional_ui_effects_by_key.get(effect_key);
                AdditionalUiEffectData {
                    key: effect_key.clone(),
                    text: localize(
                        &format!("unit_abilities_additional_ui_effects_localised_text_{effect_key}"),
                        get,
                        effect_key,
                    ),
                    sort_order: data.map(|d| d.sort_order),
                    effect_state: data.map(|d| d.effect_state.clone()),
                }
            })
            .collect();
        effects.sort_by(|a, b| {
            a.sort_order
                .unwrap_or(0.0)
                .partial_cmp(&b.sort_order.unwrap_or(0.0))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        tooltip.additional_ui_effects = effects;

        result
            .ability_tooltips_by_key
            .push((ability_key.clone(), tooltip));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::abilities::{AbilityGroup, Phase, PhaseStatEffect, UnitAbility};

    fn special(key: &str) -> UnitSpecialAbility {
        UnitSpecialAbility {
            key: key.into(),
            target_intercept_range: 0.0,
            recharge_time: 0.0,
            active_time: 0.0,
            effect_range: 0.0,
            affect_self: false,
            num_effected_friendly_units: 0.0,
            num_effected_enemy_units: 0.0,
            target_friends: false,
            target_enemies: false,
            target_self: false,
            mana_cost: 0.0,
            miscast_chance: 0.0,
            min_range: 0.0,
            activated_projectile: None,
            bombardment: None,
            vortex: None,
        }
    }

    fn ability(key: &str, icon: &str, over: Option<&str>) -> UnitAbility {
        UnitAbility {
            key: key.into(),
            icon_name: icon.into(),
            kind: "spell".into(),
            source_type: "magic".into(),
            overpower_option: over.map(String::from),
        }
    }

    fn loc_fn(entries: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            entries
                .iter()
                .find(|(key, _)| *key == k)
                .map(|(_, v)| v.to_string())
        }
    }

    /// Mirrors `abilityTooltipLore.node.test.ts`.
    #[test]
    fn lore_group_is_the_non_composite_one_also_for_an_upgraded_spell() {
        let mut t = AbilityTables::default();
        t.effect_to_unit_ability_enables.upsert(
            "effect_leech",
            vec![
                AbilityEnableMapping {
                    unit_ability_key: "leech".into(),
                    bonus_value_id: "enable".into(),
                },
                AbilityEnableMapping {
                    unit_ability_key: "leech".into(),
                    bonus_value_id: "enable_overcharge".into(),
                },
            ],
        );
        t.unit_abilities_by_key
            .upsert("leech", ability("leech", "leech.png", Some("leech_up")));
        t.unit_abilities_by_key
            .upsert("leech_up", ability("leech_up", "leech.png", None));
        t.unit_special_abilities_by_key.upsert("leech", special("leech"));
        t.unit_special_abilities_by_key
            .upsert("leech_up", special("leech_up"));
        t.ability_to_group_keys
            .upsert("leech", vec!["lore_necrarch".into(), "lore_death".into()]);
        t.ability_to_group_keys
            .upsert("leech_up", vec!["all_lore_spells".into()]);
        for (key, icon, composite) in [
            ("lore_necrarch", "necrarch.png", true),
            ("lore_death", "death.png", false),
            ("all_lore_spells", "all.png", true),
        ] {
            t.special_ability_groups_by_key.upsert(
                key,
                AbilityGroup {
                    key: key.into(),
                    icon_path: icon.into(),
                    is_composite: composite,
                },
            );
        }
        let get = loc_fn(&[
            ("special_ability_groups_name_lore_death", "Lore of Death"),
            ("special_ability_groups_name_lore_necrarch", "Necrarch Lore Pool"),
            ("special_ability_groups_name_all_lore_spells", "Other Spells"),
        ]);
        let result = build_ability_tooltips(&["effect_leech".to_string()], &t, &get, &|_| true);
        let by: HashMap<_, _> = result.ability_tooltips_by_key.iter().cloned().collect();
        assert_eq!(by["leech"].lore_group_name, "Lore of Death");
        // the upgrade also looks at the spell it upgrades; its own composite group does not win
        assert_eq!(by["leech_up"].lore_group_name, "Lore of Death");
        // the overcast enable resolves to the upgrade, the plain one stays
        let mappings = &result.reduced_effect_to_unit_ability_enables[0].1;
        assert_eq!(mappings.len(), 2);
        assert_eq!(mappings[0].unit_ability_key, "leech");
        assert_eq!(mappings[1].unit_ability_key, "leech_up");
        assert_eq!(
            result.ability_tooltips_by_key.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            ["leech", "leech_up"]
        );
        assert_eq!(by["leech"].lore_icon_path.as_deref(), Some("death.png"));
    }

    #[test]
    fn bonus_text_rounds_like_javascript() {
        // integer deltas print without decimals; others round to two places
        assert_eq!(bonus_value_presentation("mult", 1.25, "x").0, "+25%");
        assert_eq!(bonus_value_presentation("mult", 0.8, "x").0, "-20%");
        assert_eq!(bonus_value_presentation("add", 7.0, "x").0, "+7");
        assert_eq!(bonus_value_presentation("add", -2.5, "x").0, "-2.5");
        assert_eq!(bonus_value_presentation("add", 12.346, "scalar_speed").0, "+12.35%");
        assert_eq!(bonus_value_presentation("add", 0.0, "x").0, "0");
        assert_eq!(js_round(-2.5), -2.0);
        assert_eq!(js_round(2.5), 3.0);
    }

    #[test]
    fn ui_paths_and_loc_icons() {
        assert_eq!(
            normalize_ui_path("ui/Battle UI//ability_icons\\Foo", true).as_deref(),
            Some("ui\\battle ui\\ability_icons\\foo.png")
        );
        assert_eq!(
            normalize_ui_path("a\\b.DDS", true).as_deref(),
            Some("a\\b.dds")
        );
        assert_eq!(normalize_ui_path("  ", true), None);
        assert_eq!(
            extract_icon_path_from_loc("x [[img:ui/Types/Spell]][[/img]] y").as_deref(),
            Some("ui\\types\\spell.png")
        );
        assert_eq!(extract_icon_path_from_loc("[[img:]][[/img]]"), None);
        assert_eq!(extract_icon_path_from_loc("no tag"), None);
    }

    /// The statistics, bonuses, direct damage and affected units of a spell with a phase.
    #[test]
    fn stats_bonuses_and_direct_damage() {
        let mut t = AbilityTables::default();
        t.effect_to_unit_ability_enables.upsert(
            "e",
            vec![AbilityEnableMapping {
                unit_ability_key: "bolt".into(),
                bonus_value_id: "enable".into(),
            }],
        );
        t.unit_abilities_by_key
            .upsert("bolt", ability("bolt", "bolt", None));
        let mut s = special("bolt");
        s.target_enemies = true;
        s.num_effected_enemy_units = 3.0;
        s.effect_range = -1.0;
        s.recharge_time = 30.0;
        s.miscast_chance = 0.1;
        t.unit_special_abilities_by_key.upsert("bolt", s);
        t.ability_to_phase_ids.upsert("bolt", vec!["p1".into()]);
        t.phases_by_id.upsert(
            "p1",
            Phase {
                id: "p1".into(),
                damage_amount: 10.0,
                max_damaged_entities: 4.0,
                hp_change_frequency: 2.0,
                duration: 5.554,
                fatigue_change_ratio: -0.25,
                affects_allies: false,
                affects_enemies: true,
            },
        );
        t.phase_stat_effects_by_phase_id.upsert(
            "p1",
            vec![PhaseStatEffect {
                stat: "scalar_speed".into(),
                value: 1.5,
                how: "mult".into(),
            }],
        );
        t.ui_unit_stat_icons_by_stat
            .upsert("scalar_speed", "ui/unit_stats/speed".to_string());
        t.additional_ui_effects_by_key.upsert(
            "ue1",
            crate::skills::abilities::AdditionalUiEffect {
                key: "ue1".into(),
                sort_order: 2.0,
                effect_state: "red".into(),
            },
        );
        t.ability_to_additional_ui_effect_keys
            .upsert("bolt", vec!["ue1".into(), "ue0".into()]);
        t.ability_to_auto_deactivate_flags
            .upsert("bolt", vec!["a".into(), "b".into(), "c".into()]);
        let get = loc_fn(&[
            ("unit_abilities_onscreen_name_bolt", "Bolt"),
            ("unit_ability_types_onscreen_name_spell", "[[img:ui/t]][[/img]]Spell"),
            ("special_ability_invalid_usage_flags_alt_description_a", "Alt A"),
            ("special_ability_invalid_usage_flags_flag_description_a", "Flag A"),
            ("special_ability_invalid_usage_flags_flag_description_b", "Flag B"),
            ("special_ability_invalid_usage_flags_alt_description_c", "Alt A"),
        ]);
        let result = build_ability_tooltips(&["e".to_string()], &t, &get, &|_| true);
        let tip = &result.ability_tooltips_by_key[0].1;
        assert_eq!(tip.name, "Bolt");
        assert_eq!(tip.ability_type_name, "Spell");
        assert_eq!(tip.stats.cooldown, Some(30.0));
        assert_eq!(tip.stats.effect_range, Some(f64::INFINITY));
        assert!((tip.stats.miscast_chance.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(tip.type_icon_path.as_deref(), Some("ui\\t.png"));
        assert_eq!(tip.icon_path.as_deref(), Some("ui\\battle ui\\ability_icons\\bolt.png"));
        assert_eq!(tip.affected_units_text.as_deref(), Some("Affects enemies in range(3)"));
        // alt wins over flag description; duplicates collapse; missing text is skipped
        assert_eq!(tip.enabled_if_text.as_deref(), Some("Alt A, Flag B"));
        assert_eq!(tip.bonuses.len(), 2);
        assert_eq!(tip.bonuses[0].key, "p1:scalar_speed:mult");
        assert_eq!(tip.bonuses[0].value_text, "+50%");
        assert!(tip.bonuses[0].is_positive);
        assert_eq!(tip.bonuses[1].value_text, "-25%");
        assert!(!tip.bonuses[1].is_positive);
        assert_eq!(tip.bonuses[1].label, "Vigour per second");
        // max = 10 * 4 * 0.75 / 2 = 15, min = 7.5 -> round half up 8
        let dd = tip.direct_damage.as_ref().unwrap();
        assert_eq!((dd.dps_min, dd.dps_max, dd.duration), (8.0, 15.0, Some(5.55)));
        assert_eq!(tip.stats.duration, Some(5.55));
        // sorted by sort order: the unknown effect (sort 0) first, its text falls back to the key
        assert_eq!(tip.additional_ui_effects[0].key, "ue0");
        assert_eq!(tip.additional_ui_effects[0].sort_order, None);
        assert_eq!(tip.additional_ui_effects[1].effect_state.as_deref(), Some("red"));
        assert_eq!(
            result.icon_paths_to_load,
            vec![
                "ui\\battle ui\\ability_icons\\bolt.png",
                "ui\\t.png",
                "ui\\unit_stats\\speed.png"
            ]
        );
        let json = serde_json::to_string(tip).unwrap();
        assert!(json.starts_with("{\"key\":\"bolt\",\"name\":\"Bolt\",\"description\":\"\""));
        assert!(json.contains("\"effectRange\":null"));
        assert!(json.contains("\"directDamage\":{\"dpsMin\":8,\"dpsMax\":15,\"duration\":5.55}"));
    }
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn a_ui_path_keeps_an_astral_character_at_its_end() {
        assert_eq!(normalize_ui_path(" a.png\u{12000}", false).as_deref(), Some("a.png\u{12000}"));
    }
}
