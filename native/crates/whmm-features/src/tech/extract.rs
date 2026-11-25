//! The technology tables folded the way `buildTechnologyData` reads them: rows apply vanilla first, then the mods
//! from the lowest to the highest priority, a later row of the same key replaces the earlier one in place (first
//! position, last value). Sets, nodes, links, technologies and effect junctions keep their full row record (field
//! name to text, schema order), which the save paths copy from.
use crate::input::{PackTables, TableRows, TableSpec, ALL_COLUMNS};
use crate::skills::ordmap::OrdMap;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use whmm_core::js::is_js_whitespace;

/// One table row as `schemaRowToRecord` makes it: every field, in schema order.
pub type Record = Vec<(String, String)>;

pub const TECH_TABLES: &[TableSpec] = &[
    TableSpec { name: "technology_node_sets_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_nodes_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_node_links_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_ui_tabs_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_ui_tabs_to_technology_nodes_junctions_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_ui_groups_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technology_ui_groups_to_technology_nodes_junctions_tables", columns: ALL_COLUMNS },
    TableSpec { name: "technologies_tables", columns: ALL_COLUMNS },
    TableSpec { name: "effects_tables", columns: &["effect", "icon"] },
    TableSpec { name: "technology_effects_junction_tables", columns: ALL_COLUMNS },
];

// ---------------------------------------------------------------------------------------------------------------
// The TypeScript parse helpers

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| is_js_whitespace(c as u16))
}

/// `getSchemaFieldValue`: the first field of that name.
pub fn field<'a>(record: &'a Record, name: &str) -> Option<&'a str> {
    record.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
}

/// `parseOptionalString`.
pub fn opt_string(value: Option<&str>) -> Option<String> {
    let trimmed = js_trim(value?);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

/// `Number.parseInt(text, 10)` of the longest integer prefix; `None` is NaN.
fn js_parse_int(text: &str) -> Option<f64> {
    let t = text.trim_start_matches(|c: char| is_js_whitespace(c as u16));
    let (negative, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let end = digits.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return None;
    }
    let value: f64 = digits[..end].parse().ok()?;
    Some(if negative { -value } else { value })
}

/// `Number.parseFloat`: the longest decimal prefix (or `Infinity`); `None` is NaN.
fn js_parse_float(text: &str) -> Option<f64> {
    let t = text.trim_start_matches(|c: char| is_js_whitespace(c as u16));
    let b = t.as_bytes();
    let mut i = 0;
    if matches!(b.first(), Some(b'-') | Some(b'+')) {
        i = 1;
    }
    if t[i..].starts_with("Infinity") {
        return Some(if b[0] == b'-' { f64::NEG_INFINITY } else { f64::INFINITY });
    }
    let digits_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut seen_digits = i > digits_start;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > i + 1 || seen_digits {
            seen_digits = seen_digits || j > i + 1;
            i = j;
        }
    }
    if !seen_digits {
        return None;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    t[..i].parse::<f64>().ok()
}

/// `parseOptionalNumber`: blank or not a finite number gives the fallback.
pub fn opt_int(value: Option<&str>, fallback: f64) -> f64 {
    match value {
        Some(v) if !js_trim(v).is_empty() => js_parse_int(v).filter(|n| n.is_finite()).unwrap_or(fallback),
        _ => fallback,
    }
}

/// `parseOptionalFloat`.
pub fn opt_float(value: Option<&str>, fallback: f64) -> f64 {
    match value {
        Some(v) if !js_trim(v).is_empty() => js_parse_float(v).filter(|n| n.is_finite()).unwrap_or(fallback),
        _ => fallback,
    }
}

/// `parseOptionalBool`.
pub fn opt_bool(value: Option<&str>, fallback: bool) -> bool {
    let Some(value) = value else { return fallback };
    match js_trim(value).to_lowercase().as_str() {
        "true" | "1" => true,
        "false" | "0" => false,
        _ => fallback,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The folded rows

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UiTabRow {
    pub key: String,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub sort_order: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub tier_offset: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localized_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip_string: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UiGroupRow {
    pub key: String,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub colour_red: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub colour_green: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub colour_blue: f64,
    pub colour_hex: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_background_image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_display_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GroupBoundsRow {
    pub group_key: String,
    pub top_left_node: String,
    pub bottom_right_node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_top_right_node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optional_bottom_left_node: Option<String>,
}

/// Everything the ten tables give, before any derived index. This is what the vanilla core cache stores.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawTech {
    pub sets: OrdMap<Record>,
    pub nodes: OrdMap<Record>,
    /// Keyed `parent|child`.
    pub links: OrdMap<Record>,
    pub ui_tabs: OrdMap<UiTabRow>,
    pub ui_tab_to_nodes: OrdMap<Vec<String>>,
    pub ui_groups: OrdMap<UiGroupRow>,
    pub group_bounds: OrdMap<GroupBoundsRow>,
    pub technologies: OrdMap<Record>,
    /// Effect key to its icon file.
    pub effects: OrdMap<Option<String>>,
    /// Technology key to effect key to the junction row.
    pub tech_effects: OrdMap<OrdMap<Record>>,
    /// Effect key to the first non-empty scope any junction row gave it.
    pub effect_scopes: OrdMap<String>,
}

fn record(table: &TableRows, row: usize) -> Record {
    table
        .columns
        .iter()
        .map(|(name, values)| (name.clone(), values.get(row).cloned().unwrap_or_default()))
        .collect()
}

impl RawTech {
    /// Rebuilds the lookups after deserialising.
    pub fn reindex(&mut self) {
        self.sets.reindex();
        self.nodes.reindex();
        self.links.reindex();
        self.ui_tabs.reindex();
        self.ui_tab_to_nodes.reindex();
        self.ui_groups.reindex();
        self.group_bounds.reindex();
        self.technologies.reindex();
        self.effects.reindex();
        self.tech_effects.reindex();
        for inner in self.tech_effects.values_mut() {
            inner.reindex();
        }
        self.effect_scopes.reindex();
    }

    /// Applies one pack's rows, in file order. Called for vanilla packs first, then for each mod from the lowest to
    /// the highest priority.
    pub fn apply_pack(&mut self, tables: &PackTables) {
        for t in tables.files("technology_node_sets_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                if let Some(key) = opt_string(field(&rec, "key")) {
                    self.sets.upsert(&key, rec);
                }
            }
        }
        for t in tables.files("technology_nodes_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let key = opt_string(field(&rec, "key"));
                let tech = opt_string(field(&rec, "technology_key"));
                let set = opt_string(field(&rec, "technology_node_set"));
                if let (Some(key), Some(_), Some(_)) = (key, tech, set) {
                    self.nodes.upsert(&key, rec);
                }
            }
        }
        for t in tables.files("technology_node_links_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let parent = opt_string(field(&rec, "parent_key"));
                let child = opt_string(field(&rec, "child_key"));
                if let (Some(parent), Some(child)) = (parent, child) {
                    self.links.upsert(&format!("{parent}|{child}"), rec);
                }
            }
        }
        for t in tables.files("technology_ui_tabs_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let Some(key) = opt_string(field(&rec, "key")) else { continue };
                // `localised_name ?? localized_name`: the second only when the first column does not exist
                let name = field(&rec, "localised_name").or_else(|| field(&rec, "localized_name"));
                self.ui_tabs.upsert(
                    &key,
                    UiTabRow {
                        key: key.clone(),
                        sort_order: opt_int(field(&rec, "sort_order"), 0.0),
                        tier_offset: opt_int(field(&rec, "tier_offset"), 0.0),
                        localized_name: opt_string(name),
                        tooltip_string: opt_string(field(&rec, "tooltip_string")),
                    },
                );
            }
        }
        for t in tables.files("technology_ui_tabs_to_technology_nodes_junctions_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let (Some(tab), Some(node)) = (opt_string(field(&rec, "tab")), opt_string(field(&rec, "node"))) else {
                    continue;
                };
                let nodes = self.ui_tab_to_nodes.entry_or_insert_with(&tab, Vec::new);
                if !nodes.contains(&node) {
                    nodes.push(node);
                }
            }
        }
        for t in tables.files("technology_ui_groups_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let Some(key) = opt_string(field(&rec, "key")) else { continue };
                let red = opt_int(field(&rec, "colour_red"), 0.0);
                let green = opt_int(field(&rec, "colour_green"), 0.0);
                let blue = opt_int(field(&rec, "colour_blue"), 0.0);
                let colour_hex = opt_string(field(&rec, "colour_hex")).unwrap_or_else(|| {
                    [red, green, blue]
                        .iter()
                        .map(|c| format!("{:02X}", c.clamp(0.0, 255.0) as u8))
                        .collect::<String>()
                });
                let description = field(&rec, "optional_display_desctiption").or_else(|| field(&rec, "optional_display_description"));
                self.ui_groups.upsert(
                    &key,
                    UiGroupRow {
                        key: key.clone(),
                        colour_red: red,
                        colour_green: green,
                        colour_blue: blue,
                        colour_hex,
                        optional_background_image: opt_string(field(&rec, "optional_background_image")),
                        optional_display_name: opt_string(field(&rec, "optional_display_name")),
                        optional_display_description: opt_string(description),
                    },
                );
            }
        }
        for t in tables.files("technology_ui_groups_to_technology_nodes_junctions_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let group = opt_string(field(&rec, "tech_ui_group"));
                let top_left = opt_string(field(&rec, "top_left_node"));
                let bottom_right = opt_string(field(&rec, "bottom_right_node"));
                let (Some(group_key), Some(top_left_node), Some(bottom_right_node)) = (group, top_left, bottom_right) else {
                    continue;
                };
                self.group_bounds.upsert(
                    &group_key.clone(),
                    GroupBoundsRow {
                        group_key,
                        top_left_node,
                        bottom_right_node,
                        optional_top_right_node: opt_string(field(&rec, "optional_top_right_node")),
                        optional_bottom_left_node: opt_string(field(&rec, "optional_bottom_left_node")),
                    },
                );
            }
        }
        for t in tables.files("technologies_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                if let Some(key) = opt_string(field(&rec, "key")) {
                    self.technologies.upsert(&key, rec);
                }
            }
        }
        for t in tables.files("effects_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                if let Some(key) = opt_string(field(&rec, "effect")) {
                    self.effects.upsert(&key, opt_string(field(&rec, "icon")));
                }
            }
        }
        for t in tables.files("technology_effects_junction_tables") {
            for r in 0..t.row_count {
                let rec = record(t, r);
                let (Some(tech), Some(effect)) = (opt_string(field(&rec, "technology")), opt_string(field(&rec, "effect"))) else {
                    continue;
                };
                if let Some(scope) = opt_string(field(&rec, "effect_scope")) {
                    if !self.effect_scopes.contains_key(&effect) {
                        self.effect_scopes.upsert(&effect, scope);
                    }
                }
                self.tech_effects.entry_or_insert_with(&tech, OrdMap::new).upsert(&effect, rec);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The derived model

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SetRow {
    pub key: String,
    pub node_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub campaign_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub faction_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub culture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subculture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub technology_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub localized_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tooltip_string: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeRow {
    pub node_key: String,
    pub technology_key: String,
    pub set_key: String,
    pub tier: f64,
    pub indent: f64,
    pub required_parents: f64,
    pub campaign_key: Option<String>,
    pub faction_key: Option<String>,
    pub pixel_offset_x: f64,
    pub pixel_offset_y: f64,
    pub research_points_required: f64,
    pub optional_ui_group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LinkRow {
    pub parent_key: String,
    pub child_key: String,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub parent_link_position: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub child_link_position: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub parent_link_position_offset: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub child_link_position_offset: f64,
    #[serde(serialize_with = "crate::skills::js_num")]
    #[specta(type = f64)]
    pub initial_descent_tiers: f64,
    pub visible_in_ui: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TechRow {
    pub key: String,
    pub icon_name: Option<String>,
    pub is_hidden: bool,
    pub building_level: Option<String>,
    pub research_points_required: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TechEffectRef {
    pub effect_key: String,
    pub value: Option<String>,
}

/// The raw rows plus the indexes the payloads need.
#[derive(Debug, Default)]
pub struct Tech {
    pub raw: RawTech,
    pub sets: Vec<SetRow>,
    pub nodes: Vec<NodeRow>,
    pub nodes_by_set: HashMap<String, Vec<usize>>,
    pub links: Vec<LinkRow>,
    pub technologies: Vec<TechRow>,
    pub technology_index: HashMap<String, usize>,
    pub tech_effects: HashMap<String, Vec<TechEffectRef>>,
}

const SET_COLUMNS_NAME: [&str; 2] = ["localised_name", "localized_name"];

fn normalize_building_level(level: Option<String>) -> Option<String> {
    match level.as_deref() {
        Some("wh_main_human_port_ruin") | Some("wh_main_chs_port_ruin") => None,
        _ => level,
    }
}

impl Tech {
    pub fn new(raw: RawTech) -> Tech {
        let nodes: Vec<NodeRow> = raw
            .nodes
            .iter()
            .map(|(key, rec)| NodeRow {
                node_key: key.clone(),
                technology_key: opt_string(field(rec, "technology_key")).unwrap_or_default(),
                set_key: opt_string(field(rec, "technology_node_set")).unwrap_or_default(),
                tier: opt_int(field(rec, "tier"), 0.0),
                indent: opt_int(field(rec, "indent"), 0.0),
                required_parents: opt_int(field(rec, "required_parents"), 0.0),
                campaign_key: opt_string(field(rec, "campaign_key")),
                faction_key: opt_string(field(rec, "faction_key")),
                pixel_offset_x: opt_int(field(rec, "pixel_offset_x"), 0.0),
                pixel_offset_y: opt_int(field(rec, "pixel_offset_y"), 0.0),
                research_points_required: opt_int(field(rec, "research_points_required"), 0.0),
                optional_ui_group: opt_string(field(rec, "optional_ui_group")),
            })
            .collect();
        let mut nodes_by_set: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.iter().enumerate() {
            nodes_by_set.entry(node.set_key.clone()).or_default().push(i);
        }
        let sets = raw
            .sets
            .iter()
            .map(|(key, rec)| {
                let name = SET_COLUMNS_NAME.iter().find_map(|c| field(rec, c));
                SetRow {
                    key: key.clone(),
                    node_count: nodes_by_set.get(key).map_or(0, |n| n.len() as u32),
                    campaign_key: opt_string(field(rec, "campaign_key")),
                    faction_key: opt_string(field(rec, "faction_key")),
                    culture: opt_string(field(rec, "culture")),
                    subculture: opt_string(field(rec, "subculture")),
                    technology_category: opt_string(field(rec, "technology_category")),
                    localized_name: opt_string(name),
                    tooltip_string: opt_string(field(rec, "tooltip_string")),
                }
            })
            .collect();
        let links = raw
            .links
            .values()
            .map(|rec| LinkRow {
                parent_key: opt_string(field(rec, "parent_key")).unwrap_or_default(),
                child_key: opt_string(field(rec, "child_key")).unwrap_or_default(),
                parent_link_position: opt_int(field(rec, "parent_link_position"), 2.0),
                child_link_position: opt_int(field(rec, "child_link_position"), 4.0),
                parent_link_position_offset: opt_float(field(rec, "parent_link_position_offset"), 0.0),
                child_link_position_offset: opt_float(field(rec, "child_link_position_offset"), 0.0),
                initial_descent_tiers: opt_int(field(rec, "initial_descent_tiers"), 0.0),
                visible_in_ui: opt_bool(field(rec, "visible_in_ui"), true),
            })
            .collect();
        let technologies: Vec<TechRow> = raw
            .technologies
            .iter()
            .map(|(key, rec)| TechRow {
                key: key.clone(),
                icon_name: opt_string(field(rec, "icon_name")),
                is_hidden: opt_bool(field(rec, "is_hidden"), false),
                building_level: normalize_building_level(opt_string(field(rec, "building_level"))),
                research_points_required: opt_int(field(rec, "research_points_required"), 0.0),
            })
            .collect();
        let technology_index = technologies.iter().enumerate().map(|(i, t)| (t.key.clone(), i)).collect();
        let tech_effects = raw
            .tech_effects
            .iter()
            .map(|(tech, effects)| {
                let refs = effects
                    .iter()
                    .map(|(effect, rec)| TechEffectRef { effect_key: effect.clone(), value: opt_string(field(rec, "value")) })
                    .collect();
                (tech.clone(), refs)
            })
            .collect();
        Tech { raw, sets, nodes, nodes_by_set, links, technologies, technology_index, tech_effects }
    }

    pub fn technology(&self, key: &str) -> Option<&TechRow> {
        self.technology_index.get(key).map(|&i| &self.technologies[i])
    }

    /// The icon file of an effect (`effectsForTech[key]?.icon`).
    pub fn effect_icon(&self, effect_key: &str) -> Option<&str> {
        self.raw.effects.get(effect_key).and_then(|i| i.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_helpers_match_the_typescript() {
        assert_eq!(opt_int(Some(" 12.000 "), 0.0), 12.0);
        assert_eq!(opt_int(Some("-3x"), 9.0), -3.0);
        assert_eq!(opt_int(Some("x"), 9.0), 9.0);
        assert_eq!(opt_int(Some("  "), 9.0), 9.0);
        assert_eq!(opt_int(None, 9.0), 9.0);
        assert_eq!(opt_float(Some("0.250"), 0.0), 0.25);
        assert_eq!(opt_float(Some("-.5e1z"), 0.0), -5.0);
        assert_eq!(opt_float(Some(".x"), 7.0), 7.0);
        assert_eq!(opt_float(Some("Infinity"), 7.0), 7.0);
        assert!(opt_bool(Some(" TRUE "), false));
        assert!(!opt_bool(Some("0"), true));
        assert!(opt_bool(Some("maybe"), true));
        assert_eq!(opt_string(Some("  a ")).as_deref(), Some("a"));
        assert_eq!(opt_string(Some(" ")), None);
    }
}
