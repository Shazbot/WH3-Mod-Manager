//! The payloads of the Buildings tab built over the data: the catalog (`toBuildingsCatalog` minus the session fields
//! main adds: `tableSchemas`, `dbPackPath`, `moddersPrefix`), the icon URLs and clone source pack paths of a region view
//! (`decorateBuildingsView`) and the CAI rows of a chain (`getBuildingsCaiRows`).
//!
//! Icon URLs: the TypeScript gave a URL only when `built.icons[exactPath]` existed, which missed the icons whose cell
//! spells the path with `/` separators or another casing (`wh_main_vmp_vampire_counts/military_spending.png`,
//! `ui\Flags\...`); here an icon has a URL when its NORMALISED path was loaded (intentional difference, listed in
//! `docs/NATIVE.md`).
use super::derive::{resolve_foreign_slot_types, BuildingsForeignSlotTypeOption, BuildingsRegionView};
use super::extract::variant_loc_key;
use super::icons::{icon_base_name, BUILDING_FRAME_PATH};
use super::types::*;
use super::{JsRecord, Num};
use crate::icons::{icon_asset_url, normalize_icon_path};
use crate::skills::JsObject;
use std::collections::HashSet;
use whmm_core::collation;
use whmm_core::js::cmp_utf16;

/// Which icons were loaded, and the generation the URLs carry.
pub struct IconUrls<'a> {
    pub loaded: &'a HashSet<String>,
    pub generation: u32,
}

impl IconUrls<'_> {
    /// `assetUrl`: a URL for a loaded icon (by its normalised path).
    pub fn url(&self, path: Option<&str>) -> Option<String> {
        let path = path.filter(|p| !p.is_empty())?;
        self.loaded.contains(&normalize_icon_path(path)).then(|| icon_asset_url(self.generation, path))
    }
}

row_view! {
    pub struct BuildingsIconOption {
        pub path: String,
        pub name: String,
        pub icon_url: String,
    }
}

row_view! {
    /// `BuildingsCatalog` without `dbPackPath`, `tableSchemas` and `moddersPrefix` (main adds them).
    pub struct BuildingsCatalog {
        pub campaigns: Vec<BuildingsOption>,
        pub regions: Vec<BuildingsRegionOption>,
        pub cultures: Vec<BuildingsOption>,
        pub subcultures: Vec<BuildingsSubcultureOption>,
        pub factions: Vec<BuildingsFactionOption>,
        pub settlement_types: Vec<BuildingsOption>,
        pub foreign_slot_types: Vec<BuildingsForeignSlotTypeOption>,
        pub units: Vec<BuildingsOption>,
        pub unit_groups: Vec<BuildingsOption>,
        pub unit_groups_by_unit: JsRecord<Vec<String>>,
        pub culture_variants_by_building: JsRecord<Vec<BuildingVariantRow>>,
        pub building_icons: Vec<BuildingsIconOption>,
        pub effects: Vec<BuildingsEffectOption>,
        pub effect_scopes: Vec<String>,
        pub chain_keys: Vec<String>,
        pub next_numeric_ids: JsRecord<Num>,
    }
}

/// `toBuildingsCatalog`. `building_icon_paths` are the icons of the browse folder (a fact of the build, not of the
/// pending rows).
pub fn build_catalog(data: &BuiltBuildingsData, building_icon_paths: &[String], icons: &IconUrls<'_>) -> BuildingsCatalog {
    let mut building_icons: Vec<BuildingsIconOption> = building_icon_paths
        .iter()
        .filter_map(|path| {
            let icon_url = icons.url(Some(path))?;
            Some(BuildingsIconOption { path: path.clone(), name: icon_base_name(path), icon_url })
        })
        .collect();
    building_icons.sort_by(|a, b| collation::compare(&a.name, &b.name).then_with(|| collation::compare(&a.path, &b.path)));

    let mut unit_groups_by_unit: JsRecord<Vec<String>> = JsRecord::new();
    for (unit_group, units) in data.garrison_units_by_group.iter() {
        for unit in units {
            unit_groups_by_unit.get_or_insert_with(&unit.unit_key, Vec::new).push(unit_group.clone());
        }
    }
    let mut chain_keys: Vec<String> = data.chains.keys().cloned().collect();
    chain_keys.sort_by(|a, b| cmp_utf16(a, b));

    BuildingsCatalog {
        campaigns: data.campaigns.clone(),
        regions: data.regions.clone(),
        cultures: data.cultures.clone(),
        subcultures: data.subcultures.clone(),
        factions: data.factions.clone(),
        settlement_types: data.settlement_types.clone(),
        foreign_slot_types: resolve_foreign_slot_types(data),
        units: data.units.clone(),
        unit_groups: data.unit_groups.clone(),
        unit_groups_by_unit,
        culture_variants_by_building: data.variants_by_level.clone(),
        building_icons,
        effects: data.effects.clone(),
        effect_scopes: data.effect_scopes.clone(),
        chain_keys,
        next_numeric_ids: data.next_numeric_ids.clone(),
    }
}

/// What `decorateBuildingsView` reads besides the icon set.
pub struct DecorateCtx<'a> {
    pub icons: IconUrls<'a>,
    /// Variant `icon` cell as a bare lower case name -> the packed file that holds it.
    pub icon_path_by_base_name: &'a JsRecord<String>,
    /// The base data's clone source pack paths.
    pub clone_paths: Option<&'a BuildingsCloneSourcePackPaths>,
    /// The vanilla `db.pack`, the clone source of a row no pack of the list claims.
    pub db_pack_path: &'a str,
}

const EFFECT_ICON_PREFIX: &str = "ui\\campaign ui\\effect_bundles\\";

/// `decorateBuildingsView`: the frame, tile and effect icon URLs, unit card URLs and the clone source pack paths.
pub fn decorate_view(view: &mut BuildingsRegionView, ctx: &DecorateCtx<'_>) {
    view.building_frame_url = ctx.icons.url(Some(BUILDING_FRAME_PATH));
    let db = || ctx.db_pack_path.to_string();
    for band in &mut view.bands {
        for column in &mut band.columns {
            for tile in &mut column.tiles {
                let variant_source = tile.variant.as_ref().and_then(|v| {
                    ctx.clone_paths?
                        .culture_variants
                        .get(&variant_loc_key(&tile.level_key, &v.culture, &v.subculture, &v.faction))
                        .cloned()
                });
                tile.clone_source_pack_path = Some(
                    variant_source
                        .or_else(|| ctx.clone_paths.and_then(|c| c.levels.get(&tile.level_key).cloned()))
                        .unwrap_or_else(db),
                );
                tile.icon_url = tile
                    .icon_path
                    .as_deref()
                    .filter(|p| !p.is_empty())
                    .and_then(|p| ctx.icon_path_by_base_name.get(&icon_base_name(p)))
                    .and_then(|packed| ctx.icons.url(Some(packed)));
                for effect in &mut tile.effects {
                    effect.icon_url = effect
                        .icon
                        .as_deref()
                        .filter(|i| !i.is_empty())
                        .and_then(|icon| ctx.icons.url(Some(&format!("{EFFECT_ICON_PREFIX}{icon}"))));
                }
                let rows = tile.recruitable_rows.iter_mut().flatten();
                for unit in tile.garrison.iter_mut().chain(tile.recruitable.iter_mut()).chain(rows) {
                    unit.card_url = ctx.icons.url(unit.card_path.as_deref());
                }
            }
        }
        band.clone_source_pack_path =
            Some(ctx.clone_paths.and_then(|c| c.sets.get(&band.set_key).cloned()).unwrap_or_else(db));
    }
}

row_view! {
    /// `getBuildingsCaiRows`: a chain's CAI rows, by table.
    pub struct BuildingsCaiRows {
        pub rows_by_table: JsObject<Vec<JsRecord<String>>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub super_chain: Opt,
    }
}

/// The whole CAI rows of one chain (the building values, then the synergies) and its superchain.
pub fn cai_rows(data: &BuiltBuildingsData, chain_key: &str) -> BuildingsCaiRows {
    let mut rows_by_table: Vec<(String, Vec<JsRecord<String>>)> = Vec::new();
    if let Some(values) = data.cai_values_by_chain.get(chain_key).filter(|v| !v.is_empty()) {
        rows_by_table.push(("cai_construction_system_building_values_tables".to_string(), values.clone()));
    }
    if let Some(synergies) = data.cai_synergies_by_chain.get(chain_key).filter(|v| !v.is_empty()) {
        rows_by_table.push(("cai_construction_system_synergies_tables".to_string(), synergies.clone()));
    }
    BuildingsCaiRows { rows_by_table: JsObject(rows_by_table), super_chain: data.chains.get(chain_key).map(|c| c.super_chain.clone()) }
}

#[cfg(test)]
mod cai_rows_wire_tests {
    use super::*;

    /// The Electron handler turned a null `superChain` into an absent field; the Tauri text is this serialisation.
    #[test]
    fn a_chain_the_model_does_not_know_has_no_super_chain_field_and_an_empty_one_stays_empty() {
        let unknown = BuildingsCaiRows { rows_by_table: JsObject(Vec::new()), super_chain: None };
        assert_eq!(serde_json::to_string(&unknown).unwrap(), r#"{"rowsByTable":{}}"#);
        let without = BuildingsCaiRows { rows_by_table: JsObject(Vec::new()), super_chain: Some(String::new()) };
        assert_eq!(serde_json::to_string(&without).unwrap(), r#"{"rowsByTable":{},"superChain":""}"#);
    }
}
