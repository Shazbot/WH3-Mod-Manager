//! The payloads the skills commands answer with: one tree (`buildSkillsForSubtype`, the renderer's `SkillsData`),
//! the editor's pickers (`getSkillsEditorData`) and the ancillary ability cards (`getAncillaryAbilityTooltips`).
//! Key order and omitted `undefined` fields follow the TypeScript objects.
use super::abilities::AbilityTables;
use super::extract::{Effect, NodeLink, SkillsCore, SubtypeAndSet};
use super::localize::{
    append_localizations, pick_effect_attributes, pick_tagged_images_for_texts, skill_lock_texts,
    skill_set_culture_data, subtypes_to_localized_names, SkillLockTexts, UnitAttributeText,
};
use super::tooltips::{build_ability_tooltips, AbilityTooltip};
use super::tree::{build_tree_skills, pick_tree_node_data, OrderedRequirement, TreeSkill};
use super::{js_num, JsObject};
use crate::effects::{get_raw_effect_localization, GetLoc};
use crate::icons::icon_asset_url;
use serde::Serialize;
use std::collections::HashSet;
use whmm_core::js::cmp_utf16;

/// Asks whether an icon exists, registering it for loading when it is found for the first time. Skill and effect
/// icons were all registered by the build; tooltip and tagged icons are found here, per tree.
pub type EnsureIcon<'a> = &'a mut dyn FnMut(&str) -> bool;

/// `SkillsData` of the renderer.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsTree {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub current_subtype: String,
    pub current_subtype_index: u32,
    pub current_skills: Vec<TreeSkill>,
    pub subtype_to_num_sets: JsObject<u32>,
    pub subtypes_to_set: JsObject<Vec<String>>,
    pub subtype_and_sets: Vec<SubtypeAndSet>,
    pub set_to_culture: JsObject<String>,
    pub cultures_to_localized_names: JsObject<String>,
    pub node_links: JsObject<Vec<NodeLink>>,
    pub node_requirements: JsObject<OrderedRequirement>,
    pub node_to_skill_locks: JsObject<Vec<(String, f64)>>,
    pub icons: JsObject<String>,
    pub ability_tooltips_by_key: JsObject<AbilityTooltip>,
    pub effect_to_unit_ability_enables: JsObject<Vec<super::abilities::AbilityEnableMapping>>,
    pub tagged_images: JsObject<String>,
    pub effect_attributes: JsObject<Vec<UnitAttributeText>>,
    pub skill_lock_texts: SkillLockTexts,
    pub subtypes: Vec<String>,
    pub subtypes_to_localized_names: JsObject<String>,
}

fn unique_effect_keys(skills: &[TreeSkill]) -> Vec<String> {
    let mut seen = HashSet::new();
    skills
        .iter()
        .flat_map(|s| s.effects.iter().map(|e| e.effect_key.clone()))
        .filter(|k| seen.insert(k.clone()))
        .collect()
}

const CAMPAIGN_SKILLS: &str = "ui\\campaign ui\\skills\\";
const BATTLE_ABILITY_ICONS: &str = "ui\\battle ui\\ability_icons\\";
const EFFECT_BUNDLES: &str = "ui\\campaign ui\\effect_bundles\\";

/// `pickIconsForSkills`: asset URLs of what the tree draws, among the icons that exist.
fn pick_icons(
    ensure: EnsureIcon<'_>,
    generation: u32,
    skills: &[TreeSkill],
    extra: &[String],
) -> JsObject<String> {
    let mut picked: Vec<(String, String)> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut take = |path: String, ensure: &mut dyn FnMut(&str) -> bool| {
        if ensure(&path) && seen.insert(path.clone()) {
            let url = icon_asset_url(generation, &path);
            picked.push((path, url));
        }
    };
    for skill in skills {
        if !skill.img.is_empty() {
            let icon = super::extract::normalize_skill_icon_path(&skill.img);
            take(format!("{CAMPAIGN_SKILLS}{icon}"), ensure);
            take(format!("{BATTLE_ABILITY_ICONS}{icon}"), ensure);
        }
        for effect in &skill.effects {
            if let Some(icon) = effect.icon.as_deref().filter(|i| !i.is_empty()) {
                take(format!("{EFFECT_BUNDLES}{icon}"), ensure);
            }
        }
    }
    for path in extra {
        take(path.clone(), ensure);
    }
    JsObject(picked)
}

/// `buildSkillsForSubtype`. `None` when the subtype has no set at `index`.
#[allow(clippy::too_many_arguments)]
pub fn build_skills_tree(
    core: &SkillsCore,
    abilities: &AbilityTables,
    get: GetLoc<'_>,
    subtype: &str,
    index: usize,
    request_id: Option<&str>,
    generation: u32,
    ensure: EnsureIcon<'_>,
) -> Option<SkillsTree> {
    let sets = &core.subtypes_to_set.iter().find(|(k, _)| k == subtype)?.1;
    let set = sets.get(index)?;
    let nodes: Vec<String> = core.set_to_nodes.get(set).cloned().unwrap_or_default();
    let mut skills = build_tree_skills(core, &nodes);
    append_localizations(&mut skills, get, &core.effects_to_effect_data);
    let effect_keys = unique_effect_keys(&skills);
    let tooltips = build_ability_tooltips(&effect_keys, abilities, get, &|_| true);
    let effect_attributes = pick_effect_attributes(&skills, &core.unit_attributes, get);
    let texts: Vec<&str> = skills
        .iter()
        .flat_map(|s| {
            std::iter::once(s.localized_description.as_deref())
                .chain(s.effects.iter().map(|e| e.localized_key.as_deref()))
        })
        .flatten()
        .chain(
            effect_attributes
                .iter()
                .flat_map(|(_, a)| a.iter().map(|a| a.description.as_str())),
        )
        .collect();
    let tagged_images = pick_tagged_images_for_texts(texts, &core.tagged_images);
    let mut tooltip_icon_paths = tooltips.icon_paths_to_load.clone();
    tooltip_icon_paths.extend(tagged_images.iter().map(|(_, p)| p.clone()));
    let node_data = pick_tree_node_data(core, &nodes, &skills);
    let icons = pick_icons(ensure, generation, &skills, &tooltip_icon_paths);
    let (set_to_culture, cultures_to_localized_names) =
        skill_set_culture_data(&core.subtype_and_sets, &core.culture, get);
    let subtypes: Vec<String> = core.subtypes_to_set.iter().map(|(k, _)| k.clone()).collect();
    let subtype_to_num_sets = JsObject(
        core.subtypes_to_set
            .iter()
            .map(|(k, v)| (k.clone(), v.len() as u32))
            .collect(),
    );
    Some(SkillsTree {
        request_id: request_id.map(str::to_string),
        current_subtype: subtype.to_string(),
        current_subtype_index: index as u32,
        current_skills: skills,
        subtype_to_num_sets,
        subtypes_to_set: JsObject(core.subtypes_to_set.clone()),
        subtype_and_sets: core.subtype_and_sets.clone(),
        set_to_culture: JsObject(set_to_culture),
        cultures_to_localized_names: JsObject(cultures_to_localized_names),
        node_links: JsObject(node_data.node_links),
        node_requirements: JsObject(node_data.node_requirements),
        node_to_skill_locks: JsObject(node_data.node_to_skill_locks),
        icons,
        ability_tooltips_by_key: JsObject(tooltips.ability_tooltips_by_key),
        effect_to_unit_ability_enables: JsObject(tooltips.reduced_effect_to_unit_ability_enables),
        tagged_images: JsObject(tagged_images),
        effect_attributes: JsObject(effect_attributes),
        skill_lock_texts: skill_lock_texts(get),
        subtypes_to_localized_names: JsObject(subtypes_to_localized_names(&subtypes, get)),
        subtypes,
    })
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorEffect {
    pub effect_key: String,
    pub localized_key: String,
    pub icon: String,
    pub priority: String,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorSkillEffect {
    pub effect_key: String,
    pub effect_scope: String,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub level: f64,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct EditorSkill {
    pub key: String,
    pub localized_name: String,
    pub localized_description: String,
    pub icon_path: String,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub max_level: f64,
    #[serde(serialize_with = "js_num")]
    #[specta(type = f64)]
    pub unlock_rank: f64,
    pub effects: Vec<EditorSkillEffect>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct EditorSkillIcon {
    pub path: String,
    pub name: String,
}

/// `SkillsEditorData`.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsEditorData {
    pub all_effects: Vec<EditorEffect>,
    pub all_skills: Vec<EditorSkill>,
    pub all_skill_icons: Vec<EditorSkillIcon>,
    pub icons: JsObject<String>,
    pub tagged_images: JsObject<String>,
}

fn strip_icon_extension(name: &str) -> &str {
    let lower = name.to_lowercase();
    for ext in [".png", ".jpg", ".jpeg"] {
        if lower.ends_with(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// `getSkillsEditorData`. `present_icons` lists the icons that exist (in insertion order) after `ensure` ran for the
/// tagged icons, so the caller passes a closure producing them.
pub fn build_editor_data(
    core: &SkillsCore,
    get: GetLoc<'_>,
    generation: u32,
    ensure: EnsureIcon<'_>,
    present_icons: &dyn Fn() -> Vec<String>,
) -> SkillsEditorData {
    let mut character_effect_keys: HashSet<&str> = HashSet::new();
    for (_, effects) in &core.skills_to_effects {
        for effect in effects {
            if effect.effect_scope.starts_with("character_") {
                character_effect_keys.insert(effect.effect_key.as_str());
            }
        }
    }
    let all_effects: Vec<EditorEffect> = core
        .effects_in_order
        .iter()
        .filter(|ed| character_effect_keys.contains(ed.key.as_str()))
        .map(|ed| EditorEffect {
            effect_key: ed.key.clone(),
            localized_key: get_raw_effect_localization(&ed.key, get, true),
            icon: ed.icon.clone(),
            priority: ed.priority.clone(),
        })
        .collect();
    let tagged_images = pick_tagged_images_for_texts(
        all_effects.iter().map(|e| e.localized_key.as_str()),
        &core.tagged_images,
    );
    for (_, path) in &tagged_images {
        ensure(path);
    }
    let effects_by_skill: std::collections::HashMap<&str, &Vec<Effect>> = core
        .skills_to_effects
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect();
    let all_skills = core
        .skills
        .iter()
        .map(|skill| EditorSkill {
            key: skill.key.clone(),
            localized_name: get(&format!("character_skills_localised_name_{}", skill.key))
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| skill.key.clone()),
            localized_description: get(&format!(
                "character_skills_localised_description_{}",
                skill.key
            ))
            .unwrap_or_default(),
            icon_path: skill.icon_path.clone(),
            max_level: skill.max_level,
            unlock_rank: skill.unlock_rank,
            effects: effects_by_skill
                .get(skill.key.as_str())
                .into_iter()
                .flat_map(|v| v.iter())
                .map(|e| EditorSkillEffect {
                    effect_key: e.effect_key.clone(),
                    effect_scope: e.effect_scope.clone(),
                    level: e.level,
                    value: e.value.clone(),
                    icon: e.icon.clone(),
                    priority: e.priority.clone(),
                })
                .collect(),
        })
        .collect();
    let present = present_icons();
    let mut skill_icons: Vec<&String> = present
        .iter()
        .filter(|p| p.starts_with(CAMPAIGN_SKILLS))
        .collect();
    skill_icons.sort_by(|a, b| cmp_utf16(a, b));
    let all_skill_icons = skill_icons
        .into_iter()
        .map(|path| EditorSkillIcon {
            path: path.clone(),
            name: strip_icon_extension(&path[CAMPAIGN_SKILLS.len()..]).to_string(),
        })
        .collect();
    let icons = JsObject(
        present
            .iter()
            .map(|p| (p.clone(), icon_asset_url(generation, p)))
            .collect(),
    );
    SkillsEditorData {
        all_effects,
        all_skills,
        all_skill_icons,
        icons,
        tagged_images: JsObject(tagged_images),
    }
}

/// `AncillaryAbilityTooltips`.
#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryAbilityTooltips {
    pub by_effect: JsObject<Vec<AbilityTooltip>>,
    pub icons: JsObject<String>,
}

/// `getAncillaryAbilityTooltips`: the abilities an ancillary's effects grant (`enable*` mappings only).
pub fn build_ancillary_tooltips(
    abilities: &AbilityTables,
    get: GetLoc<'_>,
    effect_keys: &[String],
    generation: u32,
    ensure: EnsureIcon<'_>,
) -> AncillaryAbilityTooltips {
    let mut unique: Vec<String> = Vec::new();
    for key in effect_keys {
        if !unique.contains(key) {
            unique.push(key.clone());
        }
    }
    let built = build_ability_tooltips(&unique, abilities, get, &|m| {
        m.bonus_value_id.starts_with("enable")
    });
    let mut icons: Vec<(String, String)> = Vec::new();
    for path in &built.icon_paths_to_load {
        if ensure(path) {
            icons.push((path.clone(), icon_asset_url(generation, path)));
        }
    }
    let mut by_effect: Vec<(String, Vec<AbilityTooltip>)> = Vec::new();
    for effect_key in effect_keys {
        if by_effect.iter().any(|(k, _)| k == effect_key) {
            continue;
        }
        let mut seen: HashSet<&str> = HashSet::new();
        let list: Vec<AbilityTooltip> = built
            .reduced_effect_to_unit_ability_enables
            .iter()
            .find(|(k, _)| k == effect_key)
            .into_iter()
            .flat_map(|(_, mappings)| mappings.iter())
            .filter_map(|m| {
                built
                    .ability_tooltips_by_key
                    .iter()
                    .find(|(k, _)| *k == m.unit_ability_key)
                    .map(|(_, t)| t)
            })
            .filter(|t| seen.insert(t.key.as_str()))
            .cloned()
            .collect();
        if !list.is_empty() {
            by_effect.push((effect_key.clone(), list));
        }
    }
    AncillaryAbilityTooltips {
        by_effect: JsObject(by_effect),
        icons: JsObject(icons),
    }
}

/// What `createNewSkillTree` mutates: a new empty set copied from the first set of the subtype. Returns the new set
/// key and its index among the subtype's sets.
pub fn stage_new_set(core: &mut SkillsCore, subtype: &str, set_key: &str) -> usize {
    let original = core
        .subtype_and_sets
        .iter()
        .find(|s| s.agent_subtype == subtype)
        .cloned();
    let or_empty = |f: fn(&SubtypeAndSet) -> &String| {
        original.as_ref().map(|o| f(o).clone()).filter(|v| !v.is_empty())
    };
    core.subtype_and_sets.push(SubtypeAndSet {
        key: set_key.to_string(),
        agent_subtype: subtype.to_string(),
        agent_key: or_empty(|o| &o.agent_key).unwrap_or_default(),
        campaign_key: or_empty(|o| &o.campaign_key).unwrap_or_default(),
        faction_key: or_empty(|o| &o.faction_key).unwrap_or_default(),
        subculture: or_empty(|o| &o.subculture).unwrap_or_default(),
        for_army: or_empty(|o| &o.for_army).unwrap_or_else(|| "false".to_string()),
        for_navy: or_empty(|o| &o.for_navy).unwrap_or_else(|| "false".to_string()),
    });
    let list = match core.subtypes_to_set.iter().position(|(k, _)| k == subtype) {
        Some(i) => &mut core.subtypes_to_set[i].1,
        None => {
            core.subtypes_to_set.push((subtype.to_string(), Vec::new()));
            &mut core.subtypes_to_set.last_mut().expect("just pushed").1
        }
    };
    list.push(set_key.to_string());
    let index = list.len() - 1;
    core.set_to_nodes.insert(set_key.to_string(), Vec::new());
    index
}

/// `getDefaultSkillsSubtype`.
pub fn default_subtype(core: &SkillsCore) -> Option<String> {
    if core
        .subtypes_to_set
        .iter()
        .any(|(k, v)| k == "wh_main_emp_karl_franz" && !v.is_empty())
    {
        return Some("wh_main_emp_karl_franz".to_string());
    }
    core.subtypes_to_set.first().map(|(k, _)| k.clone())
}
