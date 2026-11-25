//! The Visuals tab's part list (`getVisualsUnitParts`): per land unit, its visual parts with the animation profile
//! each plays (`getPartAnimationProfile`) and the custom battle mount group.
use super::assemble::{Built, UnitModel, VisualPart};
use crate::skills::JsObject;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerUnitPartInfo")]
pub struct UnitPartInfo {
    pub role: String,
    pub label: String,
    pub variant_mesh_path: String,
    /// `ground`, `rider`, `flying` or `riderFlying`.
    pub animation_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerUnitPartsInfo")]
pub struct UnitPartsInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_name: Option<String>,
    /// Land-unit key of the custom-battle base unit this unit's mount group is built around.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mount_group: Option<String>,
    pub parts: Vec<UnitPartInfo>,
}

/// `getUnitViewerAnimationProfile`.
fn unit_profile(unit: &UnitModel) -> &'static str {
    let flying = unit.base_entity.fly_speed.0 > 0.0 || unit.mount_entity.as_ref().is_some_and(|m| m.fly_speed.0 > 0.0);
    match (unit.mount_entity.is_some(), flying) {
        (true, true) => "riderFlying",
        (true, false) => "rider",
        (false, true) => "flying",
        (false, false) => "ground",
    }
}

/// `getPartAnimationProfile`: crew on an engine stand; crew seated directly on a mount use the mounted rider family.
pub fn part_animation_profile(part: &VisualPart, unit: &UnitModel) -> &'static str {
    match part.role.as_str() {
        "mount" => {
            if unit.mount_entity.as_ref().is_some_and(|m| m.fly_speed.0 > 0.0) { "flying" } else { "ground" }
        }
        "engine" => "ground",
        "crew" if unit.visual_parts.iter().any(|p| p.role == "engine") => {
            if unit.base_entity.fly_speed.0 > 0.0 { "flying" } else { "ground" }
        }
        _ => unit_profile(unit),
    }
}

/// The `units` record `getVisualsUnitParts` answers: only units with two parts or more, or in a mount group.
pub fn unit_parts(built: &Built) -> JsObject<UnitPartsInfo> {
    let base_unit_keys: HashSet<&str> = built.units.iter().filter_map(|u| u.mount_base_unit.as_deref()).collect();
    let mut out: Vec<(String, UnitPartsInfo)> = Vec::new();
    for unit in &built.units {
        let parts: Vec<UnitPartInfo> = unit
            .visual_parts
            .iter()
            .map(|part| UnitPartInfo {
                role: part.role.clone(),
                label: part.label.clone(),
                variant_mesh_path: part.variant_mesh_path.clone(),
                animation_profile: part_animation_profile(part, unit).to_string(),
            })
            .collect();
        let mount_group = match &unit.mount_base_unit {
            Some(base) => built.unit(base).map(|b| b.land_unit_key.clone()),
            None => base_unit_keys.contains(unit.key.as_str()).then(|| unit.land_unit_key.clone()),
        };
        if parts.len() < 2 && mount_group.is_none() {
            continue;
        }
        let info = UnitPartsInfo { mount_name: unit.mount_name.clone(), mount_group, parts };
        // a later unit of the same land unit replaces the earlier one in place
        match out.iter().position(|(k, _)| *k == unit.land_unit_key) {
            Some(at) => out[at].1 = info,
            None => out.push((unit.land_unit_key.clone(), info)),
        }
    }
    JsObject(out)
}
