//! The built Buildings dataset (`BuiltBuildingsData`, `src/buildingsData/types.ts`). Field order is the order the
//! TypeScript object literal gives its keys, which is the order `JSON.stringify` writes them; `None` is `undefined`
//! (omitted); records are [`JsRecord`]s (JS enumeration order).
use super::{ser_record_skip_none, JsRecord, Num};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

macro_rules! row_struct {
    ($(#[$m:meta])* pub struct $name:ident { $($(#[$fm:meta])* pub $f:ident : $t:ty,)* }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
        #[serde(rename_all = "camelCase")]
        pub struct $name { $($(#[$fm])* pub $f: $t,)* }
    };
}

pub type Opt = Option<String>;

row_struct! {
    pub struct BuildingChainRow {
        pub key: String,
        pub super_chain: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub chain_category: Opt,
        pub sort_order: Num,
        #[serde(skip_serializing_if = "Option::is_none")] pub tier_icon: Opt,
        pub can_be_dismantled: bool,
        pub is_foreign_slot_chain: bool,
        pub localized_name: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub tooltip: Opt,
    }
}

row_struct! {
    pub struct BuildingLevelRow {
        pub level_key: String,
        pub chain: String,
        pub level: Num,
        pub create_time: Num,
        pub create_cost: Num,
        pub upkeep_cost: Num,
        pub food_cost: Num,
        pub development_point_cost: Num,
        pub only_in_capital: bool,
        pub faction_unique: bool,
        pub visible_in_ui: bool,
        pub primary_slot_level_requirement: Num,
        #[serde(skip_serializing_if = "Option::is_none")] pub instance_key: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub commodity: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub resource_requirement: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub religion_requirement: Opt,
        pub raw_values: Arc<JsRecord<String>>,
    }
}

row_struct! {
    pub struct BuildingVariantRow {
        pub building: String,
        pub culture: String,
        pub subculture: String,
        pub faction: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub short_description: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon: Opt,
        pub disables: bool,
        pub display_tooltip: bool,
        #[serde(skip_serializing_if = "Option::is_none")] pub frame_override: Opt,
        pub specificity: Num,
        pub raw_values: Arc<JsRecord<String>>,
    }
}

row_struct! {
    pub struct BuildingSetRow {
        pub key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon: Opt,
        pub sort_order: Num,
        pub colour_r: Num,
        pub colour_g: Num,
        pub colour_b: Num,
        pub show_in_ui: bool,
        pub localized_name: String,
    }
}

row_struct! {
    pub struct BuildingSetBinding {
        #[serde(skip_serializing_if = "Option::is_none")] pub chain: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub level: Opt,
        pub set: String,
        pub exclude: bool,
    }
}

row_struct! {
    pub struct ChainSetItem {
        pub set: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub chain: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub super_chain: Opt,
        pub remove: bool,
    }
}

row_struct! {
    pub struct PermittedChainRow {
        pub slot_template: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub chain: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub chain_set: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub super_chain: Opt,
        pub remove: bool,
    }
}

row_struct! {
    pub struct RegionSlot {
        pub campaign: String,
        pub region: String,
        pub slot_template: String,
        pub slot_type: String,
        pub id: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub is_foreign_slot: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")] pub slot_set: Opt,
    }
}

row_struct! {
    pub struct ForeignSlotTemplate {
        #[serde(rename = "type")] pub type_: String,
        pub slot_set: String,
        pub slot_template: String,
        pub slot_type: String,
        pub id: String,
    }
}

row_struct! {
    pub struct HordeSlotTemplate {
        pub force_type: String,
        pub slot_template: String,
        pub slot_type: String,
        pub id: String,
    }
}

row_struct! {
    pub struct StartPosSettlement {
        pub campaign: String,
        pub region: String,
        pub settlement_id: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub settlement_type: Opt,
        pub buildings: Vec<String>,
    }
}

row_struct! {
    pub struct AvailabilityRow {
        pub id: String,
        pub set_id: String,
        pub culture: String,
        pub sub_culture: String,
        pub faction: String,
        pub campaign: String,
    }
}

row_struct! {
    pub struct SettlementTypeBinding {
        pub chain: String,
        pub settlement_type: String,
        pub exclude: bool,
    }
}

row_struct! {
    pub struct CampaignBuildingChainSlotUnlock {
        pub building_chain: String,
        pub level: Num,
        pub active_slot_count: Num,
    }
}

row_struct! {
    pub struct Upgrade {
        pub from: String,
        pub to: String,
    }
}

row_struct! {
    pub struct BuildingEffectRow {
        pub building: String,
        pub effect_key: String,
        pub scope: String,
        pub value: Num,
        pub localized_key: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub icon: Opt,
    }
}

row_struct! {
    pub struct BuildingUnitRow {
        pub unit_key: String,
        pub localized_name: String,
        #[serde(skip_serializing_if = "Option::is_none")] pub card_path: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub faction: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub xp: Option<Num>,
        #[serde(skip_serializing_if = "Option::is_none")] pub unit_group: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub priority: Option<Num>,
    }
}

row_struct! {
    pub struct VariantLoc {
        #[serde(skip_serializing_if = "Option::is_none")] pub name: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub short: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub long: Opt,
    }
}

row_struct! {
    pub struct BuildingsOption {
        pub key: String,
        pub localized_name: String,
    }
}

row_struct! {
    pub struct BuildingsRegionOption {
        pub key: String,
        pub localized_name: String,
        pub campaigns: Vec<String>,
    }
}

row_struct! {
    pub struct BuildingsSubcultureOption {
        pub key: String,
        pub culture: String,
        pub localized_name: String,
    }
}

row_struct! {
    pub struct BuildingsFactionOption {
        pub key: String,
        pub subculture: String,
        pub military_group: String,
        pub is_quest_faction: bool,
        pub is_rebel: bool,
        #[serde(skip_serializing_if = "Option::is_none")] pub flag_path: Opt,
        pub culture: String,
        pub localized_name: String,
    }
}

row_struct! {
    pub struct BuildingsEffectOption {
        pub key: String,
        pub localized_name: String,
        pub used_by_buildings: bool,
        #[serde(skip_serializing_if = "Option::is_none")] pub preferred_scope: Opt,
    }
}

row_struct! {
    pub struct EffectMeta {
        #[serde(skip_serializing_if = "Option::is_none")] pub icon: Opt,
        #[serde(skip_serializing_if = "Option::is_none")] pub description: Opt,
    }
}

row_struct! {
    pub struct RegionProvince {
        pub province: String,
        pub is_capital: bool,
    }
}

row_struct! {
    pub struct BuildingsCloneSourcePackPaths {
        pub levels: JsRecord<String>,
        pub culture_variants: JsRecord<String>,
        pub sets: JsRecord<String>,
    }
}

/// `BuiltBuildingsData`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltBuildingsData {
    pub super_chains: JsRecord<Vec<String>>,
    pub chains: JsRecord<BuildingChainRow>,
    pub levels_by_key: JsRecord<BuildingLevelRow>,
    pub level_keys_by_chain: JsRecord<Vec<String>>,
    pub variants_by_level: JsRecord<Vec<BuildingVariantRow>>,
    pub instances: JsRecord<Num>,
    pub sets: JsRecord<BuildingSetRow>,
    pub set_bindings: Vec<BuildingSetBinding>,
    #[serde(serialize_with = "ser_record_skip_none")]
    pub chain_set_parents: JsRecord<Option<String>>,
    pub chain_set_items: JsRecord<Vec<ChainSetItem>>,
    pub permitted_by_template: JsRecord<Vec<PermittedChainRow>>,
    pub super_chains_by_template: JsRecord<Vec<String>>,
    pub region_slot_templates: JsRecord<Vec<RegionSlot>>,
    pub foreign_region_slot_templates: JsRecord<Vec<RegionSlot>>,
    pub foreign_slot_templates_by_type: JsRecord<Vec<ForeignSlotTemplate>>,
    pub horde_slot_templates: Vec<HordeSlotTemplate>,
    pub start_pos_settlements: JsRecord<Vec<StartPosSettlement>>,
    pub campaign_map_settlement_climates: JsRecord<String>,
    pub availability_sets_by_chain: JsRecord<Vec<String>>,
    pub availabilities_by_set_id: JsRecord<Vec<AvailabilityRow>>,
    pub settlement_type_bindings: JsRecord<Vec<SettlementTypeBinding>>,
    pub ownership_content_packs_by_chain: JsRecord<Vec<String>>,
    pub ownership_content_packs_by_level: JsRecord<Vec<String>>,
    pub campaign_building_chain_slot_unlocks_by_chain: JsRecord<Vec<CampaignBuildingChainSlotUnlock>>,
    pub upgrades: Vec<Upgrade>,
    pub effects_by_level: JsRecord<Vec<BuildingEffectRow>>,
    pub garrison_units_by_group: JsRecord<Vec<BuildingUnitRow>>,
    pub garrison_by_level: JsRecord<Vec<BuildingUnitRow>>,
    pub recruitable_by_level: JsRecord<Vec<BuildingUnitRow>>,
    pub variant_loc: JsRecord<VariantLoc>,
    pub campaigns: Vec<BuildingsOption>,
    pub regions: Vec<BuildingsRegionOption>,
    pub cultures: Vec<BuildingsOption>,
    pub subcultures: Vec<BuildingsSubcultureOption>,
    pub factions: Vec<BuildingsFactionOption>,
    pub settlement_types: Vec<BuildingsOption>,
    pub climates: Vec<BuildingsOption>,
    pub region_provinces: JsRecord<RegionProvince>,
    pub provinces: Vec<BuildingsOption>,
    pub units: Vec<BuildingsOption>,
    pub unit_groups: Vec<BuildingsOption>,
    pub effects: Vec<BuildingsEffectOption>,
    pub effect_scopes: Vec<String>,
    pub effect_meta: JsRecord<EffectMeta>,
    pub cai_values_by_chain: JsRecord<Vec<JsRecord<String>>>,
    pub cai_synergies_by_chain: JsRecord<Vec<JsRecord<String>>>,
    pub next_numeric_ids: JsRecord<Num>,
    /// The vanilla construction-panel frame (base64 PNG), set after the build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub building_frame: Option<String>,
    /// Source packs for the rows DB Clone can open, set after the build.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clone_source_pack_paths: Option<BuildingsCloneSourcePackPaths>,
}
