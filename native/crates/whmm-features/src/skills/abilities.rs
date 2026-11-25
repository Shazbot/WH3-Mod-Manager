//! The 17 ability tables the skill tooltips read (`getSkillsData`, `buildSkillsData`), folded in incrementally like
//! [`super::extract::RawCore`]: vanilla first, then the mods from the lowest to the highest priority, a later row
//! replacing an earlier one with the same key (first position, last value: a JS object assignment).
//!
//! Follows the TypeScript cold path. The warm overlay (`overlay.ts`) read only three columns of
//! `unit_special_abilities_tables`; that was a bug of the overlay, not a rule.
use super::ordmap::OrdMap;
use crate::effects::js_number;
use crate::input::{Accessor, PackTables, TableSpec};
use serde::{Deserialize, Serialize};

pub const ABILITY_TABLES: &[TableSpec] = &[
    TableSpec {
        name: "effect_bonus_value_unit_ability_junctions_tables",
        columns: &["effect", "bonus_value_id", "unit_ability"],
    },
    TableSpec {
        name: "unit_abilities_tables",
        columns: &["key", "icon_name", "type", "source_type", "overpower_option"],
    },
    TableSpec {
        name: "unit_special_abilities_tables",
        columns: &[
            "key",
            "target_intercept_range",
            "recharge_time",
            "active_time",
            "effect_range",
            "affect_self",
            "num_effected_friendly_units",
            "num_effected_enemy_units",
            "target_friends",
            "target_enemies",
            "target_self",
            "mana_cost",
            "miscast_chance",
            "min_range",
            "activated_projectile",
            "bombardment",
            "vortex",
        ],
    },
    TableSpec {
        name: "projectile_bombardments_tables",
        columns: &["bombardment_key", "projectile_type", "num_projectiles"],
    },
    TableSpec {
        name: "projectiles_tables",
        columns: &[
            "key",
            "damage",
            "ap_damage",
            "projectile_number",
            "explosion_type",
            "spawned_vortex",
        ],
    },
    TableSpec {
        name: "projectiles_explosions_tables",
        columns: &[
            "key",
            "detonation_damage",
            "detonation_damage_ap",
            "detonation_radius",
            "detonation_duration",
        ],
    },
    TableSpec {
        name: "battle_vortexs_tables",
        columns: &[
            "vortex_key",
            "damage",
            "damage_ap",
            "duration",
            "goal_radius",
            "start_radius",
            "movement_speed",
            "num_vortexes",
        ],
    },
    TableSpec {
        name: "special_ability_to_special_ability_phase_junctions_tables",
        columns: &["special_ability", "phase"],
    },
    TableSpec {
        name: "special_ability_phases_tables",
        columns: &[
            "id",
            "damage_amount",
            "max_damaged_entities",
            "hp_change_frequency",
            "duration",
            "fatigue_change_ratio",
            "affects_allies",
            "affects_enemies",
        ],
    },
    TableSpec {
        name: "special_ability_phase_stat_effects_tables",
        columns: &["phase", "stat", "value", "how"],
    },
    TableSpec {
        name: "ui_unit_stats_tables",
        columns: &["key", "icon"],
    },
    TableSpec {
        name: "_kv_unit_ability_scaling_rules_tables",
        columns: &["key", "value"],
    },
    TableSpec {
        name: "unit_abilities_to_additional_ui_effects_juncs_tables",
        columns: &["ability", "effect"],
    },
    TableSpec {
        name: "unit_abilities_additional_ui_effects_tables",
        columns: &["key", "sort_order", "effect_state"],
    },
    TableSpec {
        name: "special_ability_to_auto_deactivate_flags_tables",
        columns: &["special_ability", "deactivate_flag"],
    },
    TableSpec {
        name: "special_ability_groups_to_unit_abilities_junctions_tables",
        columns: &["special_ability_groups", "unit_special_abilities"],
    },
    TableSpec {
        name: "special_ability_groups_tables",
        columns: &["ability_group", "icon_path", "is_composite_group"],
    },
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AbilityEnableMapping {
    pub unit_ability_key: String,
    pub bonus_value_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitAbility {
    pub key: String,
    pub icon_name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub source_type: String,
    pub overpower_option: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnitSpecialAbility {
    pub key: String,
    pub target_intercept_range: f64,
    pub recharge_time: f64,
    pub active_time: f64,
    pub effect_range: f64,
    pub affect_self: bool,
    pub num_effected_friendly_units: f64,
    pub num_effected_enemy_units: f64,
    pub target_friends: bool,
    pub target_enemies: bool,
    pub target_self: bool,
    pub mana_cost: f64,
    pub miscast_chance: f64,
    pub min_range: f64,
    pub activated_projectile: Option<String>,
    pub bombardment: Option<String>,
    pub vortex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bombardment {
    pub key: String,
    pub num_projectiles: f64,
    pub projectile_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Projectile {
    pub key: String,
    pub damage: f64,
    pub ap_damage: f64,
    pub projectile_number: f64,
    pub explosion_type: Option<String>,
    pub spawned_vortex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Explosion {
    pub key: String,
    pub detonation_damage: f64,
    pub detonation_damage_ap: f64,
    pub detonation_radius: f64,
    pub detonation_duration: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Vortex {
    pub key: String,
    pub damage: f64,
    pub damage_ap: f64,
    pub duration: f64,
    pub goal_radius: f64,
    pub start_radius: f64,
    pub movement_speed: f64,
    pub num_vortexes: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub id: String,
    pub damage_amount: f64,
    pub max_damaged_entities: f64,
    pub hp_change_frequency: f64,
    pub duration: f64,
    pub fatigue_change_ratio: f64,
    pub affects_allies: bool,
    pub affects_enemies: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PhaseStatEffect {
    pub stat: String,
    pub value: f64,
    pub how: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdditionalUiEffect {
    pub key: String,
    pub sort_order: f64,
    pub effect_state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbilityGroup {
    pub key: String,
    pub icon_path: String,
    pub is_composite: bool,
}

/// Every ability table, keyed the way `getSkillsData` keys them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AbilityTables {
    pub effect_to_unit_ability_enables: OrdMap<Vec<AbilityEnableMapping>>,
    pub unit_abilities_by_key: OrdMap<UnitAbility>,
    pub unit_special_abilities_by_key: OrdMap<UnitSpecialAbility>,
    pub bombardments_by_key: OrdMap<Bombardment>,
    pub projectiles_by_key: OrdMap<Projectile>,
    pub explosions_by_key: OrdMap<Explosion>,
    pub vortexes_by_key: OrdMap<Vortex>,
    pub ability_to_phase_ids: OrdMap<Vec<String>>,
    pub phases_by_id: OrdMap<Phase>,
    pub phase_stat_effects_by_phase_id: OrdMap<Vec<PhaseStatEffect>>,
    pub ui_unit_stat_icons_by_stat: OrdMap<String>,
    pub kv_direct_damage_min_unary: f64,
    pub kv_direct_damage_large: f64,
    pub ability_to_additional_ui_effect_keys: OrdMap<Vec<String>>,
    pub additional_ui_effects_by_key: OrdMap<AdditionalUiEffect>,
    pub ability_to_auto_deactivate_flags: OrdMap<Vec<String>>,
    pub ability_to_group_keys: OrdMap<Vec<String>>,
    pub special_ability_groups_by_key: OrdMap<AbilityGroup>,
}

impl Default for AbilityTables {
    fn default() -> Self {
        AbilityTables {
            effect_to_unit_ability_enables: OrdMap::new(),
            unit_abilities_by_key: OrdMap::new(),
            unit_special_abilities_by_key: OrdMap::new(),
            bombardments_by_key: OrdMap::new(),
            projectiles_by_key: OrdMap::new(),
            explosions_by_key: OrdMap::new(),
            vortexes_by_key: OrdMap::new(),
            ability_to_phase_ids: OrdMap::new(),
            phases_by_id: OrdMap::new(),
            phase_stat_effects_by_phase_id: OrdMap::new(),
            ui_unit_stat_icons_by_stat: OrdMap::new(),
            kv_direct_damage_min_unary: 0.5,
            kv_direct_damage_large: 0.75,
            ability_to_additional_ui_effect_keys: OrdMap::new(),
            additional_ui_effects_by_key: OrdMap::new(),
            ability_to_auto_deactivate_flags: OrdMap::new(),
            ability_to_group_keys: OrdMap::new(),
            special_ability_groups_by_key: OrdMap::new(),
        }
    }
}

/// `parseNumber`: empty or not finite is 0.
fn number(text: &str) -> f64 {
    match js_number(text) {
        Some(v) if v.is_finite() => v,
        _ => 0.0,
    }
}

/// `parseBool`.
fn boolean(text: &str) -> bool {
    text == "true" || text == "1"
}

fn some(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn push_unique(map: &mut OrdMap<Vec<String>>, key: &str, value: &str) {
    let list = map.entry_or_insert_with(key, Vec::new);
    if !list.iter().any(|v| v == value) {
        list.push(value.to_string());
    }
}

impl AbilityTables {
    pub fn reindex(&mut self) {
        self.effect_to_unit_ability_enables.reindex();
        self.unit_abilities_by_key.reindex();
        self.unit_special_abilities_by_key.reindex();
        self.bombardments_by_key.reindex();
        self.projectiles_by_key.reindex();
        self.explosions_by_key.reindex();
        self.vortexes_by_key.reindex();
        self.ability_to_phase_ids.reindex();
        self.phases_by_id.reindex();
        self.phase_stat_effects_by_phase_id.reindex();
        self.ui_unit_stat_icons_by_stat.reindex();
        self.ability_to_additional_ui_effect_keys.reindex();
        self.additional_ui_effects_by_key.reindex();
        self.ability_to_auto_deactivate_flags.reindex();
        self.ability_to_group_keys.reindex();
        self.special_ability_groups_by_key.reindex();
    }

    /// Folds one pack's rows in.
    pub fn apply_pack(&mut self, tables: &PackTables) {
        for t in tables.files("effect_bonus_value_unit_ability_junctions_tables") {
            let a = Accessor::new(t, &["effect", "bonus_value_id", "unit_ability"]);
            for r in 0..t.row_count {
                let (effect, bonus, ability) = (a.get(0, r), a.get(1, r), a.get(2, r));
                if effect.is_empty() || bonus.is_empty() || ability.is_empty() {
                    continue;
                }
                let list = self
                    .effect_to_unit_ability_enables
                    .entry_or_insert_with(effect, Vec::new);
                if !list
                    .iter()
                    .any(|m| m.unit_ability_key == ability && m.bonus_value_id == bonus)
                {
                    list.push(AbilityEnableMapping {
                        unit_ability_key: ability.to_string(),
                        bonus_value_id: bonus.to_string(),
                    });
                }
            }
        }
        for t in tables.files("unit_abilities_tables") {
            let a = Accessor::new(
                t,
                &["key", "icon_name", "type", "source_type", "overpower_option"],
            );
            for r in 0..t.row_count {
                let (key, icon, kind, source) = (a.get(0, r), a.get(1, r), a.get(2, r), a.get(3, r));
                if key.is_empty() || icon.is_empty() || kind.is_empty() || source.is_empty() {
                    continue;
                }
                self.unit_abilities_by_key.upsert(
                    key,
                    UnitAbility {
                        key: key.to_string(),
                        icon_name: icon.to_string(),
                        kind: kind.to_string(),
                        source_type: source.to_string(),
                        overpower_option: some(a.get(4, r)),
                    },
                );
            }
        }
        for t in tables.files("unit_special_abilities_tables") {
            let columns = ABILITY_TABLES[2].columns;
            let a = Accessor::new(t, columns);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if key.is_empty() {
                    continue;
                }
                self.unit_special_abilities_by_key.upsert(
                    key,
                    UnitSpecialAbility {
                        key: key.to_string(),
                        target_intercept_range: number(a.get(1, r)),
                        recharge_time: number(a.get(2, r)),
                        active_time: number(a.get(3, r)),
                        effect_range: number(a.get(4, r)),
                        affect_self: boolean(a.get(5, r)),
                        num_effected_friendly_units: number(a.get(6, r)),
                        num_effected_enemy_units: number(a.get(7, r)),
                        target_friends: boolean(a.get(8, r)),
                        target_enemies: boolean(a.get(9, r)),
                        target_self: boolean(a.get(10, r)),
                        mana_cost: number(a.get(11, r)),
                        miscast_chance: number(a.get(12, r)),
                        min_range: number(a.get(13, r)),
                        activated_projectile: some(a.get(14, r)),
                        bombardment: some(a.get(15, r)),
                        vortex: some(a.get(16, r)),
                    },
                );
            }
        }
        for t in tables.files("projectile_bombardments_tables") {
            let a = Accessor::new(t, &["bombardment_key", "projectile_type", "num_projectiles"]);
            for r in 0..t.row_count {
                let (key, projectile) = (a.get(0, r), a.get(1, r));
                if key.is_empty() || projectile.is_empty() {
                    continue;
                }
                self.bombardments_by_key.upsert(
                    key,
                    Bombardment {
                        key: key.to_string(),
                        projectile_type: projectile.to_string(),
                        num_projectiles: number(a.get(2, r)),
                    },
                );
            }
        }
        for t in tables.files("projectiles_tables") {
            let a = Accessor::new(t, ABILITY_TABLES[4].columns);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if key.is_empty() {
                    continue;
                }
                self.projectiles_by_key.upsert(
                    key,
                    Projectile {
                        key: key.to_string(),
                        damage: number(a.get(1, r)),
                        ap_damage: number(a.get(2, r)),
                        projectile_number: number(a.get(3, r)),
                        explosion_type: some(a.get(4, r)),
                        spawned_vortex: some(a.get(5, r)),
                    },
                );
            }
        }
        for t in tables.files("projectiles_explosions_tables") {
            let a = Accessor::new(t, ABILITY_TABLES[5].columns);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if key.is_empty() {
                    continue;
                }
                self.explosions_by_key.upsert(
                    key,
                    Explosion {
                        key: key.to_string(),
                        detonation_damage: number(a.get(1, r)),
                        detonation_damage_ap: number(a.get(2, r)),
                        detonation_radius: number(a.get(3, r)),
                        detonation_duration: number(a.get(4, r)),
                    },
                );
            }
        }
        for t in tables.files("battle_vortexs_tables") {
            let a = Accessor::new(t, ABILITY_TABLES[6].columns);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if key.is_empty() {
                    continue;
                }
                self.vortexes_by_key.upsert(
                    key,
                    Vortex {
                        key: key.to_string(),
                        damage: number(a.get(1, r)),
                        damage_ap: number(a.get(2, r)),
                        duration: number(a.get(3, r)),
                        goal_radius: number(a.get(4, r)),
                        start_radius: number(a.get(5, r)),
                        movement_speed: number(a.get(6, r)),
                        num_vortexes: number(a.get(7, r)),
                    },
                );
            }
        }
        for t in tables.files("special_ability_to_special_ability_phase_junctions_tables") {
            let a = Accessor::new(t, &["special_ability", "phase"]);
            for r in 0..t.row_count {
                let (ability, phase) = (a.get(0, r), a.get(1, r));
                if ability.is_empty() || phase.is_empty() {
                    continue;
                }
                push_unique(&mut self.ability_to_phase_ids, ability, phase);
            }
        }
        for t in tables.files("special_ability_phases_tables") {
            let a = Accessor::new(t, ABILITY_TABLES[8].columns);
            for r in 0..t.row_count {
                let id = a.get(0, r);
                if id.is_empty() {
                    continue;
                }
                self.phases_by_id.upsert(
                    id,
                    Phase {
                        id: id.to_string(),
                        damage_amount: number(a.get(1, r)),
                        max_damaged_entities: number(a.get(2, r)),
                        hp_change_frequency: number(a.get(3, r)),
                        duration: number(a.get(4, r)),
                        fatigue_change_ratio: number(a.get(5, r)),
                        affects_allies: boolean(a.get(6, r)),
                        affects_enemies: boolean(a.get(7, r)),
                    },
                );
            }
        }
        for t in tables.files("special_ability_phase_stat_effects_tables") {
            let a = Accessor::new(t, &["phase", "stat", "value", "how"]);
            for r in 0..t.row_count {
                let (phase, stat, how) = (a.get(0, r), a.get(1, r), a.get(3, r));
                if phase.is_empty() || stat.is_empty() || how.is_empty() {
                    continue;
                }
                let value = number(a.get(2, r));
                let list = self
                    .phase_stat_effects_by_phase_id
                    .entry_or_insert_with(phase, Vec::new);
                match list.iter_mut().find(|e| e.stat == stat && e.how == how) {
                    Some(existing) => existing.value = value,
                    None => list.push(PhaseStatEffect {
                        stat: stat.to_string(),
                        value,
                        how: how.to_string(),
                    }),
                }
            }
        }
        for t in tables.files("ui_unit_stats_tables") {
            let a = Accessor::new(t, &["key", "icon"]);
            for r in 0..t.row_count {
                let (key, icon) = (a.get(0, r), a.get(1, r));
                if key.is_empty() || icon.is_empty() {
                    continue;
                }
                self.ui_unit_stat_icons_by_stat.upsert(key, icon.to_string());
            }
        }
        for t in tables.files("_kv_unit_ability_scaling_rules_tables") {
            let a = Accessor::new(t, &["key", "value"]);
            for r in 0..t.row_count {
                let value = number(a.get(1, r));
                match a.get(0, r) {
                    "direct_damage_damage_scale_min_unary" => self.kv_direct_damage_min_unary = value,
                    "direct_damage_large" => self.kv_direct_damage_large = value,
                    _ => {}
                }
            }
        }
        for t in tables.files("unit_abilities_to_additional_ui_effects_juncs_tables") {
            let a = Accessor::new(t, &["ability", "effect"]);
            for r in 0..t.row_count {
                let (ability, effect) = (a.get(0, r), a.get(1, r));
                if ability.is_empty() || effect.is_empty() {
                    continue;
                }
                push_unique(&mut self.ability_to_additional_ui_effect_keys, ability, effect);
            }
        }
        for t in tables.files("unit_abilities_additional_ui_effects_tables") {
            let a = Accessor::new(t, &["key", "sort_order", "effect_state"]);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if key.is_empty() {
                    continue;
                }
                self.additional_ui_effects_by_key.upsert(
                    key,
                    AdditionalUiEffect {
                        key: key.to_string(),
                        sort_order: number(a.get(1, r)),
                        effect_state: a.get(2, r).to_string(),
                    },
                );
            }
        }
        for t in tables.files("special_ability_to_auto_deactivate_flags_tables") {
            let a = Accessor::new(t, &["special_ability", "deactivate_flag"]);
            for r in 0..t.row_count {
                let (ability, flag) = (a.get(0, r), a.get(1, r));
                if ability.is_empty() || flag.is_empty() {
                    continue;
                }
                push_unique(&mut self.ability_to_auto_deactivate_flags, ability, flag);
            }
        }
        for t in tables.files("special_ability_groups_to_unit_abilities_junctions_tables") {
            let a = Accessor::new(t, &["special_ability_groups", "unit_special_abilities"]);
            for r in 0..t.row_count {
                let (group, ability) = (a.get(0, r), a.get(1, r));
                if ability.is_empty() || group.is_empty() {
                    continue;
                }
                push_unique(&mut self.ability_to_group_keys, ability, group);
            }
        }
        for t in tables.files("special_ability_groups_tables") {
            let a = Accessor::new(t, &["ability_group", "icon_path", "is_composite_group"]);
            for r in 0..t.row_count {
                let (key, icon) = (a.get(0, r), a.get(1, r));
                if key.is_empty() || icon.is_empty() {
                    continue;
                }
                self.special_ability_groups_by_key.upsert(
                    key,
                    AbilityGroup {
                        key: key.to_string(),
                        icon_path: icon.to_string(),
                        is_composite: boolean(a.get(2, r)),
                    },
                );
            }
        }
    }
}
