//! The skills data tables (the non-ability half): extraction with the exact dedupe semantics of the TypeScript
//! cold path (`getSkillsData` in `ipcMainListeners.ts`), done incrementally. [`RawCore::apply_pack`] folds one pack's
//! rows into the state (vanilla packs first, then the mods from the lowest to the highest priority); [`RawCore::derive`]
//! turns the state into the model the tree builder reads. The state is what the vanilla core cache stores, so a mod
//! overlay is just more `apply_pack` calls: one code path for cold and warm builds.
//!
//! The TypeScript's quadratic `findIndex`/`splice` dedupes are `OrdMap` upserts here (first position, last value).
use super::abilities::{AbilityTables, ABILITY_TABLES};
use super::ordmap::OrdMap;
use super::LossyF64;
use crate::effects::js_number;
use crate::input::{Accessor, PackTables, TableSpec};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const CORE_TABLES: &[TableSpec] = &[
    TableSpec {
        name: "effects_tables",
        columns: &["effect", "icon", "is_positive_value_good", "priority"],
    },
    TableSpec {
        name: "character_skill_node_sets_tables",
        columns: &[
            "key",
            "agent_subtype_key",
            "agent_key",
            "campaign_key",
            "faction_key",
            "subculture",
            "for_army",
            "for_navy",
        ],
    },
    TableSpec {
        name: "cultures_subcultures_tables",
        columns: &["subculture", "culture"],
    },
    TableSpec {
        name: "factions_tables",
        columns: &["key", "subculture"],
    },
    TableSpec {
        name: "faction_agent_permitted_subtypes_tables",
        columns: &["faction", "subtype", "mod_disabled"],
    },
    TableSpec {
        name: "character_skill_node_set_items_tables",
        columns: &["set", "item", "mod_disabled"],
    },
    TableSpec {
        name: "character_skill_node_links_tables",
        columns: &[
            "child_key",
            "parent_key",
            "link_type",
            "parent_link_position",
            "child_link_position",
            "parent_link_position_offset",
            "child_link_position_offset",
        ],
    },
    TableSpec {
        name: "character_skill_nodes_tables",
        columns: &[
            "key",
            "character_skill_key",
            "tier",
            "indent",
            "faction_key",
            "subculture",
            "required_num_parents",
            "visible_in_ui",
        ],
    },
    TableSpec {
        name: "character_skills_tables",
        columns: &["key", "image_path", "unlocked_at_rank"],
    },
    TableSpec {
        name: "character_skills_to_level_reached_criterias_tables",
        columns: &[
            "character_skill",
            "character_level",
            "upgrade_to_skill_level",
        ],
    },
    TableSpec {
        name: "ui_tagged_images_tables",
        columns: &["key", "image_path"],
    },
    TableSpec {
        name: "effect_bonus_value_unit_attribute_junctions_tables",
        columns: &["effect", "unit_attribute"],
    },
    TableSpec {
        name: "character_skill_nodes_skill_locks_tables",
        columns: &["character_skill", "character_skill_node", "level"],
    },
    TableSpec {
        name: "character_skill_level_to_effects_junctions_tables",
        columns: &[
            "character_skill_key",
            "effect_scope",
            "level",
            "value",
            "effect_key",
        ],
    },
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectData {
    pub key: String,
    pub icon: String,
    pub is_positive: String,
    pub priority: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SubtypeAndSet {
    pub key: String,
    pub agent_subtype: String,
    pub agent_key: String,
    pub campaign_key: String,
    pub faction_key: String,
    pub subculture: String,
    pub for_army: String,
    pub for_navy: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CultureSources {
    pub subculture_to_culture: HashMap<String, String>,
    pub faction_to_subculture: HashMap<String, String>,
    pub subtype_to_factions: HashMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NodeLink {
    pub child: String,
    pub child_link_position: String,
    pub parent_link_position: String,
    pub child_link_position_offset: String,
    pub parent_link_position_offset: String,
    pub link_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeSkill {
    pub node: String,
    pub skill: String,
    pub tier: String,
    pub indent: String,
    #[serde(rename = "visibleInUI")]
    pub visible_in_ui: String,
    pub faction_key: String,
    pub subculture: String,
    /// `Number.parseInt`; `None` is NaN (serialised `null`).
    pub required_num_parents: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillRow {
    pub key: String,
    pub icon_path: String,
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    pub max_level: f64,
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    pub unlock_rank: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AutoUnlock {
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    #[specta(type = f64)]
    pub rank: f64,
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    #[specta(type = f64)]
    pub skill_level: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffectRow {
    pub key: String,
    pub effect_scope: String,
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    pub level: f64,
    pub value: String,
    pub effect_key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawCore {
    pub effects: OrdMap<EffectData>,
    pub subtype_and_sets: OrdMap<SubtypeAndSet>,
    pub culture: CultureSources,
    /// Keyed `set \0 node`.
    pub set_items: OrdMap<(String, String, String)>,
    pub node_links: OrdMap<Vec<NodeLink>>,
    pub nodes: OrdMap<NodeSkill>,
    pub skills: OrdMap<SkillRow>,
    pub auto_unlocks: HashMap<String, Vec<AutoUnlock>>,
    pub tagged_images: HashMap<String, String>,
    pub unit_attributes: HashMap<String, Vec<String>>,
    pub locks: OrdMap<Vec<(String, LossyF64)>>,
    pub skill_effects: OrdMap<EffectRow>,
    pub abilities: AbilityTables,
}

impl RawCore {
    /// After deserialising.
    pub fn reindex(&mut self) {
        self.effects.reindex();
        self.subtype_and_sets.reindex();
        self.set_items.reindex();
        self.node_links.reindex();
        self.nodes.reindex();
        self.skills.reindex();
        self.locks.reindex();
        self.skill_effects.reindex();
        self.abilities.reindex();
    }
}

/// `normalizeSkillIconPath`.
pub fn normalize_skill_icon_path(icon_path: &str) -> String {
    if icon_path.is_empty() {
        return String::new();
    }
    let path = icon_path.replace('/', "\\");
    for prefix in [
        "ui\\campaign ui\\skills\\",
        "ui\\battle ui\\ability_icons\\",
    ] {
        if path.len() >= prefix.len()
            && path.is_char_boundary(prefix.len())
            && path[..prefix.len()].eq_ignore_ascii_case(prefix)
        {
            // each `.replace(/^.../i, "")` runs in turn
            let rest = path[prefix.len()..].to_string();
            if prefix.starts_with("ui\\campaign") {
                return normalize_second(&rest);
            }
            return rest;
        }
    }
    path
}

fn normalize_second(rest: &str) -> String {
    let prefix = "ui\\battle ui\\ability_icons\\";
    if rest.len() >= prefix.len()
        && rest.is_char_boundary(prefix.len())
        && rest[..prefix.len()].eq_ignore_ascii_case(prefix)
    {
        rest[prefix.len()..].to_string()
    } else {
        rest.to_string()
    }
}

/// `normalizeTaggedImagePath`.
pub fn normalize_tagged_image_path(image_path: &str) -> String {
    whmm_core::js::lower(&image_path.replace('/', "\\"))
}

/// `Number.parseInt(text)` (radix 10 or a `0x` prefix); `None` is NaN.
pub fn js_parse_int(text: &str) -> Option<i64> {
    let t = text.trim_start_matches(|c: char| whmm_core::js::is_js_whitespace(c as u16));
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let (radix, digits) = match body.get(..2) {
        Some("0x") | Some("0X") => (16, &body[2..]),
        _ => (10, body),
    };
    let end = digits
        .find(|c: char| !c.is_digit(radix))
        .unwrap_or(digits.len());
    if end == 0 {
        return None;
    }
    let value = i64::from_str_radix(&digits[..end], radix).ok()?;
    Some(if neg { -value } else { value })
}

fn num(text: &str) -> f64 {
    js_number(text).unwrap_or(f64::NAN)
}

/// `addSkillAutoUnlock`.
pub fn add_skill_auto_unlock(
    map: &mut HashMap<String, Vec<AutoUnlock>>,
    skill: &str,
    rank: f64,
    skill_level: f64,
    replace: bool,
) {
    let unlocks = map.entry(skill.to_string()).or_default();
    if let Some(existing) = unlocks.iter_mut().find(|u| u.skill_level == skill_level) {
        if replace || rank < existing.rank {
            existing.rank = rank;
        }
    } else {
        unlocks.push(AutoUnlock { rank, skill_level });
        unlocks.sort_by(|a, b| {
            a.skill_level
                .partial_cmp(&b.skill_level)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }
}

fn is_true(value: &str) -> bool {
    value == "true" || value == "1"
}

impl RawCore {
    /// Folds one pack's rows in. `is_mod` selects the auto-unlock rule of the warm TypeScript path (a mod row replaces
    /// the rank; the cold path never did, which was a disagreement between the two paths).
    pub fn apply_pack(&mut self, tables: &PackTables, is_mod: bool) {
        self.abilities.apply_pack(tables);
        for t in tables.files("effects_tables") {
            let a = Accessor::new(t, &["effect", "icon", "is_positive_value_good", "priority"]);
            for r in 0..t.row_count {
                let key = a.get(0, r);
                if t.column("effect").is_some()
                    && t.column("is_positive_value_good").is_some()
                    && t.column("priority").is_some()
                {
                    self.effects.upsert(
                        key,
                        EffectData {
                            key: key.to_string(),
                            icon: a.get(1, r).to_string(),
                            is_positive: a.get(2, r).to_string(),
                            priority: a.get(3, r).to_string(),
                        },
                    );
                }
            }
        }
        for t in tables.files("character_skill_node_sets_tables") {
            let a = Accessor::new(
                t,
                &[
                    "key",
                    "agent_subtype_key",
                    "agent_key",
                    "campaign_key",
                    "faction_key",
                    "subculture",
                    "for_army",
                    "for_navy",
                ],
            );
            for r in 0..t.row_count {
                let (key, subtype) = (a.get(0, r), a.get(1, r));
                if key.is_empty() || subtype.is_empty() {
                    continue;
                }
                let or_default = |i: usize, d: &str| {
                    let v = a.get(i, r);
                    if v.is_empty() {
                        d.to_string()
                    } else {
                        v.to_string()
                    }
                };
                self.subtype_and_sets.upsert(
                    key,
                    SubtypeAndSet {
                        key: key.to_string(),
                        agent_subtype: subtype.to_string(),
                        agent_key: or_default(2, ""),
                        campaign_key: or_default(3, ""),
                        faction_key: or_default(4, ""),
                        subculture: or_default(5, ""),
                        for_army: or_default(6, "false"),
                        for_navy: or_default(7, "false"),
                    },
                );
            }
        }
        for t in tables.files("cultures_subcultures_tables") {
            let a = Accessor::new(t, &["subculture", "culture"]);
            for r in 0..t.row_count {
                if !a.get(0, r).is_empty() && !a.get(1, r).is_empty() {
                    self.culture
                        .subculture_to_culture
                        .insert(a.get(0, r).to_string(), a.get(1, r).to_string());
                }
            }
        }
        for t in tables.files("factions_tables") {
            let a = Accessor::new(t, &["key", "subculture"]);
            for r in 0..t.row_count {
                if !a.get(0, r).is_empty() && !a.get(1, r).is_empty() {
                    self.culture
                        .faction_to_subculture
                        .insert(a.get(0, r).to_string(), a.get(1, r).to_string());
                }
            }
        }
        for t in tables.files("faction_agent_permitted_subtypes_tables") {
            let a = Accessor::new(t, &["faction", "subtype", "mod_disabled"]);
            for r in 0..t.row_count {
                let (faction, subtype) = (a.get(0, r), a.get(1, r));
                if faction.is_empty() || subtype.is_empty() || is_true(a.get(2, r)) {
                    continue;
                }
                let factions = self
                    .culture
                    .subtype_to_factions
                    .entry(subtype.to_string())
                    .or_default();
                if !factions.iter().any(|f| f == faction) {
                    factions.push(faction.to_string());
                }
            }
        }
        for t in tables.files("character_skill_node_set_items_tables") {
            if t.column("mod_disabled").is_none() {
                continue;
            }
            let a = Accessor::new(t, &["set", "item", "mod_disabled"]);
            for r in 0..t.row_count {
                let (set, node) = (a.get(0, r), a.get(1, r));
                if set.is_empty() || node.is_empty() {
                    continue;
                }
                self.set_items.upsert(
                    &format!("{set}\0{node}"),
                    (set.to_string(), node.to_string(), a.get(2, r).to_string()),
                );
            }
        }
        for t in tables.files("character_skill_node_links_tables") {
            let a = Accessor::new(
                t,
                &[
                    "child_key",
                    "parent_key",
                    "link_type",
                    "parent_link_position",
                    "child_link_position",
                    "parent_link_position_offset",
                    "child_link_position_offset",
                ],
            );
            for r in 0..t.row_count {
                let link_type = a.get(2, r);
                if !(link_type == "REQUIRED" || link_type == "SUBSET_REQUIRED") {
                    continue;
                }
                let (child, parent) = (a.get(0, r), a.get(1, r));
                let links = self.node_links.entry_or_insert_with(parent, Vec::new);
                links.retain(|l| l.child != child);
                links.push(NodeLink {
                    child: child.to_string(),
                    child_link_position: a.get(4, r).to_string(),
                    parent_link_position: a.get(3, r).to_string(),
                    child_link_position_offset: a.get(6, r).to_string(),
                    parent_link_position_offset: a.get(5, r).to_string(),
                    link_type: link_type.to_string(),
                });
            }
        }
        for t in tables.files("character_skill_nodes_tables") {
            let a = Accessor::new(
                t,
                &[
                    "key",
                    "character_skill_key",
                    "tier",
                    "indent",
                    "faction_key",
                    "subculture",
                    "required_num_parents",
                    "visible_in_ui",
                ],
            );
            for r in 0..t.row_count {
                let (node, skill, visible) = (a.get(0, r), a.get(1, r), a.get(7, r));
                if node.is_empty() || skill.is_empty() || !(visible == "0" || visible == "1") {
                    continue;
                }
                self.nodes.upsert(
                    node,
                    NodeSkill {
                        node: node.to_string(),
                        skill: skill.to_string(),
                        tier: a.get(2, r).to_string(),
                        indent: a.get(3, r).to_string(),
                        visible_in_ui: visible.to_string(),
                        faction_key: a.get(4, r).to_string(),
                        subculture: a.get(5, r).to_string(),
                        required_num_parents: js_parse_int(a.get(6, r)),
                    },
                );
            }
        }
        for t in tables.files("character_skills_tables") {
            let a = Accessor::new(t, &["key", "image_path", "unlocked_at_rank"]);
            for r in 0..t.row_count {
                self.skills.upsert(
                    a.get(0, r),
                    SkillRow {
                        key: a.get(0, r).to_string(),
                        icon_path: normalize_skill_icon_path(a.get(1, r)),
                        max_level: 1.0,
                        unlock_rank: num(a.get(2, r)),
                    },
                );
            }
        }
        for t in tables.files("character_skills_to_level_reached_criterias_tables") {
            let a = Accessor::new(
                t,
                &[
                    "character_skill",
                    "character_level",
                    "upgrade_to_skill_level",
                ],
            );
            for r in 0..t.row_count {
                let upgrade = num(a.get(2, r));
                let level = if upgrade.is_nan() || upgrade == 0.0 {
                    1.0
                } else {
                    upgrade
                };
                add_skill_auto_unlock(
                    &mut self.auto_unlocks,
                    a.get(0, r),
                    num(a.get(1, r)),
                    level,
                    is_mod,
                );
            }
        }
        for t in tables.files("ui_tagged_images_tables") {
            let a = Accessor::new(t, &["key", "image_path"]);
            for r in 0..t.row_count {
                if !a.get(0, r).is_empty() && !a.get(1, r).is_empty() {
                    self.tagged_images.insert(
                        a.get(0, r).to_string(),
                        normalize_tagged_image_path(a.get(1, r)),
                    );
                }
            }
        }
        for t in tables.files("effect_bonus_value_unit_attribute_junctions_tables") {
            let a = Accessor::new(t, &["effect", "unit_attribute"]);
            for r in 0..t.row_count {
                let (effect, attribute) = (a.get(0, r), a.get(1, r));
                if effect.is_empty() || attribute.is_empty() {
                    continue;
                }
                let list = self.unit_attributes.entry(effect.to_string()).or_default();
                if !list.iter().any(|x| x == attribute) {
                    list.push(attribute.to_string());
                }
            }
        }
        for t in tables.files("character_skill_nodes_skill_locks_tables") {
            let a = Accessor::new(t, &["character_skill", "character_skill_node", "level"]);
            for r in 0..t.row_count {
                let level = num(a.get(2, r));
                let list = self.locks.entry_or_insert_with(a.get(1, r), Vec::new);
                if !list.iter().any(|(s, l)| s == a.get(0, r) && l.0 == level) {
                    list.push((a.get(0, r).to_string(), LossyF64(level)));
                }
            }
        }
        for t in tables.files("character_skill_level_to_effects_junctions_tables") {
            let a = Accessor::new(
                t,
                &[
                    "character_skill_key",
                    "effect_scope",
                    "level",
                    "value",
                    "effect_key",
                ],
            );
            for r in 0..t.row_count {
                let level = num(a.get(2, r));
                let row = EffectRow {
                    key: a.get(0, r).to_string(),
                    effect_scope: a.get(1, r).to_string(),
                    level,
                    value: a.get(3, r).to_string(),
                    effect_key: a.get(4, r).to_string(),
                };
                // character_skill_key + effect_key + level; NaN never equals itself, so a NaN level always appends
                let id = if level.is_nan() {
                    format!(
                        "{}\0{}\0NaN\0{}",
                        row.key,
                        row.effect_key,
                        self.skill_effects.len()
                    )
                } else {
                    format!(
                        "{}\0{}\0{}",
                        row.key,
                        row.effect_key,
                        whmm_core::js::number_to_string(level)
                    )
                };
                self.skill_effects.upsert(&id, row);
            }
        }
    }
}

/// A skill's effect as the tree builder reads it (`Effect` in `src/skills.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct Effect {
    pub key: String,
    pub effect_scope: String,
    #[serde(serialize_with = "super::js_num", deserialize_with = "super::de_num")]
    #[specta(type = f64)]
    pub level: f64,
    pub value: String,
    pub effect_key: String,
    pub icon_data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub localized_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub is_good: Option<bool>,
}

/// What the tree builder reads, derived from [`RawCore`].
#[derive(Debug, Clone, Default)]
pub struct SkillsCore {
    pub effects_to_effect_data: HashMap<String, EffectData>,
    /// The effects in table order (`Object.values(effectsToEffectData)`).
    pub effects_in_order: Vec<EffectData>,
    pub subtype_and_sets: Vec<SubtypeAndSet>,
    /// In first-seen order.
    pub subtypes_to_set: Vec<(String, Vec<String>)>,
    pub culture: CultureSources,
    pub set_to_nodes: HashMap<String, Vec<String>>,
    pub node_links: Vec<(String, Vec<NodeLink>)>,
    pub node_to_skill: HashMap<String, NodeSkill>,
    pub skills: Vec<SkillRow>,
    pub skills_to_effects: Vec<(String, Vec<Effect>)>,
    pub skills_to_auto_unlocks: HashMap<String, Vec<AutoUnlock>>,
    pub tagged_images: HashMap<String, String>,
    pub unit_attributes: HashMap<String, Vec<String>>,
    pub node_to_skill_locks: HashMap<String, Vec<(String, f64)>>,
}

impl RawCore {
    pub fn derive(&self) -> SkillsCore {
        let effects_to_effect_data: HashMap<String, EffectData> = self
            .effects
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let subtype_and_sets: Vec<SubtypeAndSet> =
            self.subtype_and_sets.values().cloned().collect();
        let mut subtypes_to_set: OrdMap<Vec<String>> = OrdMap::new();
        for s in &subtype_and_sets {
            let list = subtypes_to_set.entry_or_insert_with(&s.agent_subtype, Vec::new);
            if !list.contains(&s.key) {
                list.push(s.key.clone());
            }
        }
        // set -> nodes (unique, first position), then the disabled items removed (`mod_disabled` other than 0/false)
        let mut set_to_nodes: OrdMap<Vec<String>> = OrdMap::new();
        for (set, node, _) in self.set_items.values() {
            let list = set_to_nodes.entry_or_insert_with(set, Vec::new);
            if !list.contains(node) {
                list.push(node.clone());
            }
        }
        for (set, node, disabled) in self.set_items.values() {
            if disabled == "0" || disabled == "false" {
                continue;
            }
            if let Some(list) = set_to_nodes.get_mut(set) {
                list.retain(|n| n != node);
            }
        }
        let mut skills: Vec<SkillRow> = self.skills.values().cloned().collect();
        let skill_index: HashMap<&str, usize> = self
            .skills
            .iter()
            .enumerate()
            .map(|(i, (k, _))| (k.as_str(), i))
            .collect();
        let mut skills_to_effects: OrdMap<Vec<Effect>> = OrdMap::new();
        for row in self.skill_effects.values() {
            let data = effects_to_effect_data.get(&row.effect_key);
            skills_to_effects
                .entry_or_insert_with(&row.key, Vec::new)
                .push(Effect {
                    key: row.key.clone(),
                    effect_scope: row.effect_scope.clone(),
                    level: row.level,
                    value: row.value.clone(),
                    effect_key: row.effect_key.clone(),
                    icon_data: String::new(),
                    icon: data.map(|d| d.icon.clone()),
                    priority: data.map(|d| d.priority.clone()),
                    localized_key: None,
                    is_good: None,
                });
        }
        for (skill, effects) in skills_to_effects.iter() {
            let mut max_level = 1.0;
            for e in effects {
                if e.level > max_level {
                    max_level = e.level;
                }
            }
            if let Some(&i) = skill_index.get(skill.as_str()) {
                skills[i].max_level = max_level;
            }
        }
        SkillsCore {
            effects_in_order: self.effects.values().cloned().collect(),
            effects_to_effect_data,
            subtype_and_sets,
            subtypes_to_set: subtypes_to_set
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            culture: self.culture.clone(),
            set_to_nodes: set_to_nodes
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            node_links: self
                .node_links
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            node_to_skill: self
                .nodes
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            skills,
            skills_to_effects: skills_to_effects
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            skills_to_auto_unlocks: self.auto_unlocks.clone(),
            tagged_images: self.tagged_images.clone(),
            unit_attributes: self.unit_attributes.clone(),
            node_to_skill_locks: self
                .locks
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().map(|(s, l)| (s.clone(), l.0)).collect()))
                .collect(),
        }
    }
}

/// `getSkillAndEffectIconPaths`: both skill icon folders for every skill (the renderer falls back from one to the
/// other), then the effect bundle icons of the skills' effects, de-duplicated in first-seen order.
pub fn skill_and_effect_icon_paths(core: &SkillsCore) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |p: String| {
        if seen.insert(p.clone()) {
            out.push(p);
        }
    };
    for s in &core.skills {
        push(format!(
            "ui\\campaign ui\\skills\\{}",
            normalize_skill_icon_path(&s.icon_path)
        ));
    }
    for s in &core.skills {
        push(format!(
            "ui\\battle ui\\ability_icons\\{}",
            normalize_skill_icon_path(&s.icon_path)
        ));
    }
    let effects: HashMap<&str, &Vec<Effect>> = core
        .skills_to_effects
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    for s in &core.skills {
        for e in effects
            .get(s.key.as_str())
            .into_iter()
            .flat_map(|v| v.iter())
        {
            if let Some(icon) = core
                .effects_to_effect_data
                .get(&e.effect_key)
                .map(|d| d.icon.as_str())
                .filter(|i| !i.is_empty())
            {
                push(format!("ui\\campaign ui\\effect_bundles\\{icon}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::TableRows;

    fn pack(tables: &[(&'static str, &[(&str, &[&str])])]) -> PackTables {
        let mut out = PackTables::default();
        for (name, cols) in tables {
            let row_count = cols.first().map_or(0, |(_, v)| v.len());
            out.tables.entry(name).or_default().push(TableRows {
                file_name: format!("db\\{name}\\data__"),
                row_count,
                columns: cols
                    .iter()
                    .map(|(n, v)| (n.to_string(), v.iter().map(|s| s.to_string()).collect()))
                    .collect(),
            });
        }
        out
    }

    #[test]
    fn dedupes_keep_first_position_last_value_across_packs() {
        let mut raw = RawCore::default();
        raw.apply_pack(
            &pack(&[
                (
                    "character_skills_tables",
                    &[
                        ("key", &["a", "b"]),
                        ("image_path", &["ui/campaign ui/skills/x.png", "y.png"]),
                        ("unlocked_at_rank", &["1", "2"]),
                    ],
                ),
                (
                    "effects_tables",
                    &[
                        ("effect", &["e1"]),
                        ("icon", &["i1.png"]),
                        ("is_positive_value_good", &["true"]),
                        ("priority", &["1"]),
                    ],
                ),
                (
                    "character_skill_level_to_effects_junctions_tables",
                    &[
                        ("character_skill_key", &["a", "a"]),
                        ("effect_scope", &["s", "s"]),
                        ("level", &["1", "3"]),
                        ("value", &["5", "6"]),
                        ("effect_key", &["e1", "e1"]),
                    ],
                ),
            ]),
            false,
        );
        raw.apply_pack(
            &pack(&[
                (
                    "character_skills_tables",
                    &[
                        ("key", &["a"]),
                        ("image_path", &["z.png"]),
                        ("unlocked_at_rank", &["9"]),
                    ],
                ),
                (
                    "effects_tables",
                    &[
                        ("effect", &["e1"]),
                        ("icon", &["new.png"]),
                        ("is_positive_value_good", &["false"]),
                        ("priority", &["7"]),
                    ],
                ),
                (
                    "character_skill_level_to_effects_junctions_tables",
                    &[
                        ("character_skill_key", &["a"]),
                        ("effect_scope", &["t"]),
                        ("level", &["1"]),
                        ("value", &["50"]),
                        ("effect_key", &["e1"]),
                    ],
                ),
            ]),
            true,
        );
        let core = raw.derive();
        assert_eq!(
            core.skills
                .iter()
                .map(|s| (s.key.as_str(), s.icon_path.as_str(), s.unlock_rank))
                .collect::<Vec<_>>(),
            vec![("a", "z.png", 9.0), ("b", "y.png", 2.0)]
        );
        // maxLevel from the junction rows (levels 1 and 3), the mod row replaced level 1 in place
        assert_eq!(core.skills[0].max_level, 3.0);
        let effects = &core.skills_to_effects[0].1;
        assert_eq!(
            effects
                .iter()
                .map(|e| (e.level, e.value.as_str(), e.effect_scope.as_str()))
                .collect::<Vec<_>>(),
            vec![(1.0, "50", "t"), (3.0, "6", "s")]
        );
        // the effect data of the final merged effects table is copied onto every row, vanilla rows included
        assert_eq!(effects[1].icon.as_deref(), Some("new.png"));
        assert_eq!(effects[1].priority.as_deref(), Some("7"));
        let paths = skill_and_effect_icon_paths(&core);
        assert_eq!(paths[0], "ui\\campaign ui\\skills\\z.png");
        assert!(paths.contains(&"ui\\battle ui\\ability_icons\\y.png".to_string()));
        assert_eq!(
            paths.last().unwrap(),
            "ui\\campaign ui\\effect_bundles\\new.png"
        );
    }

    #[test]
    fn set_items_links_and_disabled_nodes() {
        let mut raw = RawCore::default();
        raw.apply_pack(
            &pack(&[
                (
                    "character_skill_node_set_items_tables",
                    &[
                        ("set", &["s", "s", "s"]),
                        ("item", &["n1", "n2", "n3"]),
                        ("mod_disabled", &["false", "false", "false"]),
                    ],
                ),
                (
                    "character_skill_node_links_tables",
                    &[
                        ("child_key", &["c1", "c2", "c3"]),
                        ("parent_key", &["p", "p", "p"]),
                        ("link_type", &["REQUIRED", "SUBSET_REQUIRED", "OTHER"]),
                        ("parent_link_position", &["a", "b", "c"]),
                        ("child_link_position", &["a", "b", "c"]),
                    ],
                ),
            ]),
            false,
        );
        raw.apply_pack(
            &pack(&[
                (
                    "character_skill_node_set_items_tables",
                    &[
                        ("set", &["s"]),
                        ("item", &["n2"]),
                        ("mod_disabled", &["true"]),
                    ],
                ),
                (
                    "character_skill_node_links_tables",
                    &[
                        ("child_key", &["c1"]),
                        ("parent_key", &["p"]),
                        ("link_type", &["SUBSET_REQUIRED"]),
                        ("parent_link_position", &["z"]),
                        ("child_link_position", &["z"]),
                    ],
                ),
            ]),
            true,
        );
        let core = raw.derive();
        assert_eq!(core.set_to_nodes["s"], vec!["n1", "n3"]);
        let links = &core.node_links[0].1;
        // the replaced link moves to the end and takes the new type and geometry; the OTHER link was filtered out
        assert_eq!(
            links
                .iter()
                .map(|l| (
                    l.child.as_str(),
                    l.link_type.as_str(),
                    l.parent_link_position.as_str()
                ))
                .collect::<Vec<_>>(),
            vec![
                ("c2", "SUBSET_REQUIRED", "b"),
                ("c1", "SUBSET_REQUIRED", "z")
            ]
        );
    }

    #[test]
    fn auto_unlocks_cultures_and_misc() {
        let mut map = HashMap::new();
        add_skill_auto_unlock(&mut map, "s", 5.0, 2.0, false);
        add_skill_auto_unlock(&mut map, "s", 3.0, 1.0, false);
        add_skill_auto_unlock(&mut map, "s", 4.0, 2.0, false);
        add_skill_auto_unlock(&mut map, "s", 8.0, 2.0, true);
        assert_eq!(
            map["s"],
            vec![
                AutoUnlock {
                    rank: 3.0,
                    skill_level: 1.0
                },
                AutoUnlock {
                    rank: 8.0,
                    skill_level: 2.0
                }
            ]
        );
        assert_eq!(
            normalize_skill_icon_path("UI/Campaign UI/Skills/a/b.png"),
            "a\\b.png"
        );
        assert_eq!(
            normalize_skill_icon_path("ui\\battle ui\\ability_icons\\q.png"),
            "q.png"
        );
        assert_eq!(js_parse_int("3abc"), Some(3));
        assert_eq!(js_parse_int("x"), None);

        let mut raw = RawCore::default();
        raw.apply_pack(
            &pack(&[
                (
                    "faction_agent_permitted_subtypes_tables",
                    &[
                        ("faction", &["f1", "f1", "f2"]),
                        ("subtype", &["st", "st", "st"]),
                        ("mod_disabled", &["false", "false", "1"]),
                    ],
                ),
                (
                    "character_skill_nodes_tables",
                    &[
                        ("key", &["n", "bad"]),
                        ("character_skill_key", &["s", "s"]),
                        ("tier", &["1", "1"]),
                        ("indent", &["0", "0"]),
                        ("faction_key", &["", ""]),
                        ("subculture", &["", ""]),
                        ("required_num_parents", &["2", "1"]),
                        ("visible_in_ui", &["1", "2"]),
                    ],
                ),
                (
                    "character_skill_nodes_skill_locks_tables",
                    &[
                        ("character_skill", &["a", "a"]),
                        ("character_skill_node", &["n", "n"]),
                        ("level", &["2", "2"]),
                    ],
                ),
            ]),
            false,
        );
        let core = raw.derive();
        assert_eq!(core.culture.subtype_to_factions["st"], vec!["f1"]);
        assert_eq!(core.node_to_skill.len(), 1);
        assert_eq!(core.node_to_skill["n"].required_num_parents, Some(2));
        assert_eq!(core.node_to_skill_locks["n"], vec![("a".to_string(), 2.0)]);
    }
}

/// Every table the skills build reads: the core ones and the ability ones.
pub fn all_table_specs() -> Vec<TableSpec> {
    CORE_TABLES.iter().chain(ABILITY_TABLES.iter()).cloned().collect()
}
