//! The answers of the panel: `toAncillariesCatalog` and `toAncillaryDetail`, minus the fields only main knows
//! (`dbPackPath`, `tableSchemas`, `moddersPrefix`). Icon URLs are set only for icons the build loaded.
use super::assemble::*;
use super::pending::{mark_pending_effects, AncillariesPendingRows};
use super::Num;
use crate::icons::{icon_asset_url, normalize_icon_path};
use crate::skills::JsObject;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use whmm_core::collation;

/// The icons a build loaded (normalised paths) and the generation the URLs carry.
pub struct IconUrls<'a> {
    pub loaded: &'a HashSet<String>,
    pub generation: u32,
}

impl IconUrls<'_> {
    /// `ancillaryIconUrl`.
    pub fn url(&self, path: Option<&str>) -> Option<String> {
        let path = path.filter(|p| !p.is_empty())?;
        self.loaded.contains(&normalize_icon_path(path)).then(|| icon_asset_url(self.generation, path))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesOption {
    pub key: String,
    pub localized_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesIconOption {
    pub path: String,
    pub name: String,
    pub icon_url: String,
}

/// `AncillariesCatalog` without `dbPackPath`, `tableSchemas` and `moddersPrefix`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesCatalog {
    pub categories: Vec<AncillaryCategoryRow>,
    pub subcategories: Vec<AncillarySubcategoryRow>,
    pub uniqueness_groupings: Vec<AncillaryUniquenessGrouping>,
    pub ancillaries: Vec<AncillarySummary>,
    pub effects: Vec<AncillariesEffectOption>,
    pub effect_scopes: Vec<String>,
    pub types: Vec<AncillariesOption>,
    pub icons: Vec<AncillariesIconOption>,
    /// None of the tables uses a synthetic numeric id; always empty.
    pub next_numeric_ids: JsObject<Num>,
}

/// `ancillaryIconName`: the file name without its folder and image extension.
fn icon_name(path: &str) -> String {
    let file = path.rsplit('\\').next().unwrap_or(path);
    let lower = file.to_ascii_lowercase();
    for ext in [".png", ".jpg", ".jpeg", ".tga", ".dds"] {
        if lower.ends_with(ext) {
            return file[..file.len() - ext.len()].to_string();
        }
    }
    file.to_string()
}

pub fn build_catalog(data: &AncillariesData, icons: &IconUrls<'_>) -> AncillariesCatalog {
    let type_icon: HashMap<&str, &str> = data.type_icons.0.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut icon_options: Vec<AncillariesIconOption> = Vec::new();
    for (_, path) in &data.type_icons.0 {
        if !seen.insert(path.as_str()) {
            continue;
        }
        if let Some(icon_url) = icons.url(Some(path)) {
            icon_options.push(AncillariesIconOption { path: path.clone(), name: icon_name(path), icon_url });
        }
    }
    icon_options.sort_by(|a, b| collation::compare(&a.name, &b.name));
    AncillariesCatalog {
        categories: data
            .categories
            .iter()
            .map(|c| AncillaryCategoryRow {
                icon_url: icons.url(c.icon_name.as_deref().map(category_icon_path).as_deref()),
                ..c.clone()
            })
            .collect(),
        subcategories: data.subcategories.clone(),
        uniqueness_groupings: data.uniqueness_groupings.clone(),
        ancillaries: data
            .ancillaries
            .iter()
            .map(|a| AncillarySummary { icon_url: icons.url(a.icon_path.as_deref()), ..a.clone() })
            .collect(),
        effects: data
            .effects
            .iter()
            .map(|e| AncillariesEffectOption {
                icon_url: icons.url(e.icon.as_deref().filter(|i| !i.is_empty()).map(effect_icon_path).as_deref()),
                ..e.clone()
            })
            .collect(),
        effect_scopes: data.effect_scopes.clone(),
        types: data
            .type_keys
            .iter()
            .map(|key| AncillariesOption {
                key: key.clone(),
                localized_name: key.clone(),
                icon_url: icons.url(type_icon.get(key.as_str()).copied()),
            })
            .collect(),
        icons: icon_options,
        next_numeric_ids: JsObject(Vec::new()),
    }
}

/// `AncillaryDetail`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryDetail {
    pub key: String,
    pub localized_name: String,
    pub category: String,
    pub subcategory: String,
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_pack_path: Option<String>,
    pub uniqueness_score: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uniqueness_grouping: Option<AncillaryUniquenessGrouping>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colour_text: Option<String>,
    pub category_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subcategory_name: Option<String>,
    pub effects: Vec<AncillaryEffectRow>,
    pub row_values: JsObject<String>,
    pub has_info_row: bool,
}

/// `toAncillaryDetail`. `data` is the data with the pending rows applied; `localizations` the BASE texts (the
/// explanation and colour text do not see pending loc rows, as in the TypeScript).
pub fn build_detail(
    data: &AncillariesData,
    localizations: &HashMap<String, String>,
    key: &str,
    pending: Option<&AncillariesPendingRows>,
    icons: &IconUrls<'_>,
) -> Option<AncillaryDetail> {
    let summary = data.ancillaries.iter().find(|a| a.key == key)?;
    let get = |loc_key: &str| localizations.get(loc_key).cloned();
    let category = data.categories.iter().find(|c| c.key == summary.category);
    let subcategory = data.subcategories.iter().find(|s| s.key == summary.subcategory);
    let effects = mark_pending_effects(data.effects_by_ancillary.get(key).map_or(&[][..], Vec::as_slice), pending)
        .into_iter()
        .map(|effect| {
            let icon_url = icons.url(effect.icon.as_deref().filter(|i| !i.is_empty()).map(effect_icon_path).as_deref());
            AncillaryEffectRow { icon_url, ..effect }
        })
        .collect();
    Some(AncillaryDetail {
        key: summary.key.clone(),
        localized_name: summary.localized_name.clone(),
        category: summary.category.clone(),
        subcategory: summary.subcategory.clone(),
        type_: summary.type_.clone(),
        icon_path: summary.icon_path.clone(),
        icon_url: icons.url(summary.icon_path.as_deref()),
        origin_pack_path: summary.origin_pack_path.clone(),
        uniqueness_score: summary.uniqueness_score,
        uniqueness_grouping: summary.uniqueness_grouping.clone(),
        explanation: resolve_ancillary_text(&get, &ancillary_explanation_loc_key(key)),
        colour_text: resolve_ancillary_text(&get, &ancillary_colour_text_loc_key(key)),
        category_name: category.map(|c| c.localized_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| summary.category.clone()),
        subcategory_name: subcategory.map(|s| s.localized_name.clone()),
        effects,
        row_values: data.row_values_by_key.get(key).cloned().unwrap_or_default(),
        has_info_row: data.info_keys.iter().any(|k| k == key),
    })
}

/// The icon paths a build asks for (`registerAncillaryIcons`), normalised and deduplicated, in the order the
/// TypeScript collected them: ancillary icons, category icons, type icons, every effect icon.
pub fn wanted_icon_paths(data: &AncillariesData) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut add = |path: String| {
        let normalized = normalize_icon_path(&path);
        if seen.insert(normalized.clone()) {
            out.push(normalized);
        }
    };
    for a in &data.ancillaries {
        if let Some(p) = a.icon_path.as_deref().filter(|p| !p.is_empty()) {
            add(p.to_string());
        }
    }
    for c in &data.categories {
        if let Some(n) = c.icon_name.as_deref().filter(|n| !n.is_empty()) {
            add(category_icon_path(n));
        }
    }
    for (_, p) in &data.type_icons.0 {
        add(p.clone());
    }
    for e in &data.effects {
        if let Some(i) = e.icon.as_deref().filter(|i| !i.is_empty()) {
            add(effect_icon_path(i));
        }
    }
    out
}
