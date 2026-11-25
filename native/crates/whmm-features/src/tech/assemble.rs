//! The payloads of the tech tree commands: the node set list, one set's tree, and the set-independent catalogs.
//! Key order and omitted `undefined` fields follow the TypeScript objects (`getTechnologyNodeSets`,
//! `getTechnologyTree`), except that the three catalogs are no longer part of a tree.
use super::extract::{GroupBoundsRow, LinkRow, SetRow, Tech, UiGroupRow, UiTabRow};
use crate::effects::{format_effect_localization, get_raw_effect_localization, GetLoc};
use crate::icons::{icon_asset_url, normalize_icon_path};
use crate::skills::JsObject;
use crate::visuals::resolve_text_replacements;
use serde::Serialize;
use std::collections::HashSet;
use whmm_core::collation;

pub const TECHNOLOGY_ICON_PREFIX: &str = "ui\\campaign ui\\technologies\\";
pub const EFFECT_ICON_PREFIX: &str = "ui\\campaign ui\\effect_bundles\\";

/// `getTechnologyIconPath`.
pub fn technology_icon_path(icon_name: Option<&str>) -> Option<String> {
    let name = icon_name?;
    if name.trim().is_empty() {
        return None;
    }
    Some(format!("{TECHNOLOGY_ICON_PREFIX}{}.png", strip_image_extension(name)))
}

/// `replace(/\.(png|jpg|jpeg)$/i, "")`.
fn strip_image_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for ext in [".png", ".jpg", ".jpeg"] {
        if lower.ends_with(ext) {
            return &name[..name.len() - ext.len()];
        }
    }
    name
}

/// `isTechnologyIconPath`.
pub fn is_technology_icon_path(path: &str) -> bool {
    path.to_lowercase().starts_with(TECHNOLOGY_ICON_PREFIX) && strip_image_extension(path).len() != path.len()
}

/// Every icon path the tech tree data can show, in the TypeScript order: each technology's icon, then every technology
/// icon file the game and the mods hold (`pack_files` are those file names), then the icon of each effect a
/// technology grants. Duplicates (case-insensitive) are dropped keeping the first spelling.
pub fn icon_paths(tech: &Tech, pack_files: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut push = |path: String| {
        if seen.insert(normalize_icon_path(&path)) {
            out.push(path);
        }
    };
    for t in &tech.technologies {
        if let Some(p) = technology_icon_path(t.icon_name.as_deref()) {
            push(p);
        }
    }
    for file in pack_files.iter().filter(|f| is_technology_icon_path(f)) {
        push(file.clone());
    }
    for effects in tech.raw.tech_effects.values() {
        for (effect_key, _) in effects.iter() {
            if let Some(icon) = tech.effect_icon(effect_key) {
                push(format!("{EFFECT_ICON_PREFIX}{icon}"));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Payload types

/// `TechEffect`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechEffectOut {
    pub effect_key: String,
    pub localized_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_data: Option<String>,
}

/// `TechnologyNodeData`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechNodeOut {
    pub node_key: String,
    pub technology_key: String,
    pub set_key: String,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub tier: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub indent: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub required_parents: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faction_key: Option<String>,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub pixel_offset_x: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub pixel_offset_y: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub research_points_required: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_ui_group: Option<String>,
    pub localized_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_data: Option<String>,
    pub is_hidden: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub building_level: Option<String>,
    pub effects: Vec<TechEffectOut>,
}

/// One set's tree (`TechnologyTreePayload` without the catalogs).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechTree {
    pub set: SetRow,
    pub nodes: Vec<TechNodeOut>,
    pub links: Vec<LinkRow>,
    pub ui_tabs: Vec<UiTabRow>,
    pub ui_tab_to_nodes: JsObject<Vec<String>>,
    pub ui_groups: Vec<UiGroupRow>,
    pub ui_group_bounds: Vec<GroupBoundsRow>,
}

/// `TechnologyCatalogEntry`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechCatalogEntry {
    pub key: String,
    pub localized_name: String,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub research_points_required: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub building_level: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub long_description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_data: Option<String>,
    pub is_hidden: bool,
    pub effects: Vec<TechEffectOut>,
}

/// `TechnologyIconEntry`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechIconEntry {
    pub path: String,
    pub name: String,
    pub icon_data: String,
}

/// The set-independent lists (`allTechnologies`, `allTechnologyIcons`, `allEffects`).
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechCatalog {
    pub all_technologies: Vec<TechCatalogEntry>,
    pub all_technology_icons: Vec<TechIconEntry>,
    pub all_effects: Vec<TechEffectOut>,
}

/// What the builders need besides the data: the loc lookup, whether an icon exists, and the asset URL generation.
pub struct Ctx<'a> {
    pub get: GetLoc<'a>,
    pub icon_exists: &'a dyn Fn(&str) -> bool,
    pub generation: u32,
}

impl Ctx<'_> {
    fn url_if_exists(&self, path: Option<&str>) -> Option<String> {
        let path = path?;
        (self.icon_exists)(path).then(|| icon_asset_url(self.generation, path))
    }

    /// `resolveTechnologyLoc`.
    fn resolve(&self, key: &str) -> Option<String> {
        let localized = (self.get)(key);
        match resolve_text_replacements(localized.as_deref(), self.get) {
            Some(resolved) if !resolved.is_empty() => Some(resolved),
            _ => localized,
        }
    }

    fn effects_of(&self, tech: &Tech, technology_key: &str) -> Vec<TechEffectOut> {
        tech.tech_effects
            .get(technology_key)
            .map(|effects| {
                effects
                    .iter()
                    .map(|effect| {
                        let icon = tech.effect_icon(&effect.effect_key).map(str::to_string);
                        let path = icon.as_ref().map(|i| format!("{EFFECT_ICON_PREFIX}{i}"));
                        TechEffectOut {
                            effect_key: effect.effect_key.clone(),
                            localized_key: format_effect_localization(&effect.effect_key, effect.value.as_deref(), self.get, false),
                            value: effect.value.clone(),
                            icon_data: self.url_if_exists(path.as_deref()),
                            icon,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }
}

fn collate_by<T>(items: &mut [T], name: impl Fn(&T) -> &str) {
    items.sort_by(|a, b| collation::compare(name(a), name(b)));
}

/// `getTechnologyNodeSets`: sorted by `localizedName || key`.
pub fn node_sets(tech: &Tech) -> Vec<SetRow> {
    let mut sets = tech.sets.clone();
    collate_by(&mut sets, |s| s.localized_name.as_deref().unwrap_or(&s.key));
    sets
}

/// `getTechnologyTree` for one set (`None` when the set does not exist).
pub fn build_tree(tech: &Tech, ctx: &Ctx<'_>, set_key: &str) -> Option<TechTree> {
    let set = tech.sets.iter().find(|s| s.key == set_key)?.clone();
    let node_indexes = tech.nodes_by_set.get(set_key).map(Vec::as_slice).unwrap_or(&[]);
    let node_set: HashSet<&str> = node_indexes.iter().map(|&i| tech.nodes[i].node_key.as_str()).collect();
    let nodes: Vec<TechNodeOut> = node_indexes
        .iter()
        .map(|&i| {
            let node = &tech.nodes[i];
            let technology = tech.technology(&node.technology_key);
            let icon_path = technology_icon_path(technology.and_then(|t| t.icon_name.as_deref()));
            TechNodeOut {
                node_key: node.node_key.clone(),
                technology_key: node.technology_key.clone(),
                set_key: node.set_key.clone(),
                tier: node.tier,
                indent: node.indent,
                required_parents: node.required_parents,
                campaign_key: node.campaign_key.clone(),
                faction_key: node.faction_key.clone(),
                pixel_offset_x: node.pixel_offset_x,
                pixel_offset_y: node.pixel_offset_y,
                research_points_required: node.research_points_required,
                optional_ui_group: node.optional_ui_group.clone(),
                localized_name: ctx
                    .resolve(&format!("technologies_onscreen_name_{}", node.technology_key))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| node.technology_key.clone()),
                short_description: ctx.resolve(&format!("technologies_short_description_{}", node.technology_key)),
                long_description: ctx.resolve(&format!("technologies_long_description_{}", node.technology_key)),
                icon_data: ctx.url_if_exists(icon_path.as_deref()),
                icon_path,
                is_hidden: technology.is_some_and(|t| t.is_hidden),
                building_level: technology.and_then(|t| t.building_level.clone()),
                effects: ctx.effects_of(tech, &node.technology_key),
            }
        })
        .collect();
    let links: Vec<LinkRow> = tech
        .links
        .iter()
        .filter(|l| node_set.contains(l.parent_key.as_str()) && node_set.contains(l.child_key.as_str()))
        .cloned()
        .collect();
    let mut ui_tab_to_nodes: Vec<(String, Vec<String>)> = Vec::new();
    let mut ui_tabs: Vec<UiTabRow> = Vec::new();
    for tab in tech.raw.ui_tabs.values() {
        let filtered: Vec<String> = tech
            .raw
            .ui_tab_to_nodes
            .get(&tab.key)
            .map(|nodes| nodes.iter().filter(|n| node_set.contains(n.as_str())).cloned().collect())
            .unwrap_or_default();
        if filtered.is_empty() {
            continue;
        }
        ui_tab_to_nodes.push((tab.key.clone(), filtered));
        ui_tabs.push(tab.clone());
    }
    ui_tabs.sort_by(|a, b| a.sort_order.total_cmp(&b.sort_order));
    for tab in &mut ui_tabs {
        let name = tab
            .localized_name
            .clone()
            .or_else(|| (ctx.get)(&format!("technology_ui_tabs_localised_name_{}", tab.key)))
            .unwrap_or_else(|| tab.key.clone());
        tab.localized_name = Some(name);
        if tab.tooltip_string.is_none() {
            tab.tooltip_string = (ctx.get)(&format!("technology_ui_tabs_tooltip_string_{}", tab.key));
        }
    }
    let mut relevant_groups: HashSet<String> = node_indexes
        .iter()
        .filter_map(|&i| tech.nodes[i].optional_ui_group.clone())
        .filter(|g| !g.trim().is_empty())
        .collect();
    for bounds in tech.raw.group_bounds.values() {
        if node_set.contains(bounds.top_left_node.as_str()) || node_set.contains(bounds.bottom_right_node.as_str()) {
            relevant_groups.insert(bounds.group_key.clone());
        }
    }
    let ui_groups: Vec<UiGroupRow> = tech
        .raw
        .ui_groups
        .values()
        .filter(|g| relevant_groups.contains(&g.key))
        .map(|g| {
            let mut group = g.clone();
            if group.optional_display_name.is_none() {
                group.optional_display_name = (ctx.get)(&format!("technology_ui_groups_optional_display_name_{}", g.key));
            }
            if group.optional_display_description.is_none() {
                group.optional_display_description =
                    (ctx.get)(&format!("technology_ui_groups_optional_display_desctiption_{}", g.key));
            }
            group
        })
        .collect();
    let ui_group_bounds: Vec<GroupBoundsRow> = tech
        .raw
        .group_bounds
        .values()
        .filter(|b| {
            relevant_groups.contains(&b.group_key)
                && node_set.contains(b.top_left_node.as_str())
                && node_set.contains(b.bottom_right_node.as_str())
        })
        .cloned()
        .collect();
    Some(TechTree { set, nodes, links, ui_tabs, ui_tab_to_nodes: JsObject(ui_tab_to_nodes), ui_groups, ui_group_bounds })
}

/// `allTechnologies`, `allTechnologyIcons` and `allEffects`. `loaded_icons` are the icon paths that exist (the build's
/// load plan), in plan order.
pub fn build_catalog(tech: &Tech, ctx: &Ctx<'_>, loaded_icons: &[String]) -> TechCatalog {
    let mut all_technologies: Vec<TechCatalogEntry> = tech
        .technologies
        .iter()
        .map(|technology| {
            let icon_path = technology_icon_path(technology.icon_name.as_deref());
            TechCatalogEntry {
                key: technology.key.clone(),
                localized_name: ctx
                    .resolve(&format!("technologies_onscreen_name_{}", technology.key))
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| technology.key.clone()),
                research_points_required: technology.research_points_required,
                building_level: technology.building_level.clone(),
                short_description: ctx.resolve(&format!("technologies_short_description_{}", technology.key)),
                long_description: ctx.resolve(&format!("technologies_long_description_{}", technology.key)),
                icon_data: ctx.url_if_exists(icon_path.as_deref()),
                icon_path,
                is_hidden: technology.is_hidden,
                effects: ctx.effects_of(tech, &technology.key),
            }
        })
        .collect();
    collate_by(&mut all_technologies, |t| if t.localized_name.is_empty() { &t.key } else { &t.localized_name });

    let mut icons: Vec<TechIconEntry> = loaded_icons
        .iter()
        .filter(|p| p.to_lowercase().starts_with(TECHNOLOGY_ICON_PREFIX))
        .map(|path| TechIconEntry {
            name: strip_image_extension(path.get(TECHNOLOGY_ICON_PREFIX.len()..).unwrap_or(path)).to_string(),
            icon_data: icon_asset_url(ctx.generation, path),
            path: path.clone(),
        })
        .collect();
    collate_by(&mut icons, |i| &i.name);

    let mut effect_keys: Vec<&str> = tech.raw.effects.iter().map(|(k, _)| k.as_str()).collect();
    let mut seen: HashSet<&str> = effect_keys.iter().copied().collect();
    for effects in tech.raw.tech_effects.values() {
        for (effect_key, _) in effects.iter() {
            if seen.insert(effect_key.as_str()) {
                effect_keys.push(effect_key.as_str());
            }
        }
    }
    let mut all_effects: Vec<TechEffectOut> = effect_keys
        .into_iter()
        .map(|key| {
            let icon = tech.effect_icon(key).map(str::to_string);
            let path = icon.as_ref().map(|i| format!("{EFFECT_ICON_PREFIX}{i}"));
            TechEffectOut {
                effect_key: key.to_string(),
                localized_key: get_raw_effect_localization(key, ctx.get, false),
                value: None,
                icon_data: ctx.url_if_exists(path.as_deref()),
                icon,
            }
        })
        .collect();
    collate_by(&mut all_effects, |e| if e.localized_key.is_empty() { &e.effect_key } else { &e.localized_key });
    TechCatalog { all_technologies, all_technology_icons: icons, all_effects }
}
