use super::assemble::*;
use super::cache;
use super::extract::{table_index, Chunk, RawUnits};
use super::parts::unit_parts;
use super::variants::{mark_mod_changes, mod_changes, ModChange, UnitVariants, Variant, VariantSource};
use crate::cache::PackIdentity;
use crate::skills::cache::CoreKey;
use std::collections::HashMap;

fn chunk(cols: &[&str], rows: &[&[&str]], origin: Option<&str>) -> Chunk {
    Chunk {
        cols: cols.iter().map(|c| c.to_string()).collect(),
        data: (0..cols.len()).map(|c| rows.iter().map(|r| r[c].to_string()).collect()).collect(),
        rows: rows.len(),
        origin: origin.map(str::to_string),
    }
}

fn add(raw: &mut RawUnits, table: &str, cols: &[&str], rows: &[&[&str]], origin: Option<&str>) {
    raw.tables[table_index(table)].push(chunk(cols, rows, origin));
}

fn build_with(raw: &RawUnits, loc: &HashMap<&str, &str>) -> Built {
    let get = |key: &str| loc.get(key).map(|v| v.to_string());
    build(raw, &get, &origin_pack_paths(raw))
}

/// Two units: a lord on a mount (with an engine-free rider) and a plain infantry unit.
fn base() -> RawUnits {
    let mut raw = RawUnits::default();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"], &[
        &["u_inf", "l_inf", "melee_infantry", "40", "g_inf"],
        &["u_lord", "l_lord", "lord", "1", "g_lord"],
    ], None);
    add(&mut raw, "land_units_tables", &["key", "man_entity", "mount", "engine", "category", "morale", "attribute_group", "shield", "damage_mod_flame"], &[
        &["l_inf", "e_man", "", "", "infantry", "55", "ag", "sh", "10"],
        &["l_lord", "e_man", "m1", "", "commander", "70", "", "", ""],
    ], None);
    add(&mut raw, "battle_entities_tables", &["key", "type", "walk_speed", "fly_speed", "hit_points"], &[
        &["e_man", "man", "4.5", "0", "100"],
        &["e_horse", "horse", "9", "0", "300"],
    ], None);
    add(&mut raw, "mounts_tables", &["key", "entity", "variant", "animation"], &[&["m1", "e_horse", "v_horse", " horse_anim "]], None);
    add(&mut raw, "variants_tables", &["variant_name", "variant_filename", "tech_folder", "scale"], &[
        &["v_man", "man_vmd", "", "1"],
        &["v_horse", "horse_vmd", "", "1.5"],
    ], None);
    add(&mut raw, "unit_variants_tables", &["unit", "variant", "faction", "unit_card", "name"], &[
        &["l_inf", "v_man", "", "card_inf", "n1"],
        &["l_lord", "v_man", "", "", "n2"],
    ], None);
    add(&mut raw, "unit_shield_types_tables", &["key", "missile_block_chance", "parry_chance"], &[&["sh", "", "30"]], None);
    add(&mut raw, "factions_tables", &["key", "subculture", "uniform_colour_primary", "uniform_colour_secondary", "uniform_colour_tertiary"], &[
        &["f_b", "sc_b", "16711680", "00ff00", "#0000FF"],
        &["f_a", "sc_a", "255", "65280", "bad"],
    ], None);
    add(&mut raw, "units_custom_battle_permissions_tables", &["unit", "faction", "general_portrait"], &[
        &["u_lord", "f_b", "ui/portholes/Lord.png"],
        &["u_inf", "f_b", ""],
    ], None);
    add(&mut raw, "ui_unit_groupings_tables", &["key", "parent_group"], &[&["g_inf", "infantry"], &["g_lord", "heroes_agents"]], None);
    add(&mut raw, "ui_unit_group_parents_tables", &["key", "order"], &[&["infantry", "3"], &["commander", "1"], &["heroes_agents", "2"]], None);
    raw
}

#[test]
fn units_groups_sorts_and_fields() {
    let loc: HashMap<&str, &str> = [
        ("land_units_onscreen_name_l_inf", "Spearmen"),
        ("land_units_onscreen_name_l_lord", "[[col:red]]Warlord[[/col]]"),
        ("cultures_subcultures_name_sc_b", "Bees"),
        ("ui_unit_group_parents_onscreen_name_commander", "Commanders"),
    ]
    .into();
    let built = build_with(&base(), &loc);
    assert_eq!(built.units.len(), 2);
    let lord = built.unit("u_lord").unwrap();
    assert_eq!(lord.name, "Warlord", "markup stripped");
    assert_eq!(lord.base_entity.walk_speed.0, 4.5);
    assert_eq!(lord.mount_entity.as_ref().unwrap().kind, "horse");
    assert_eq!(lord.shield_block.0, 0.0, "missile_block_chance present but empty does not fall back");
    assert_eq!(built.unit("u_inf").unwrap().shield_block.0, 0.0, "no shield row");
    // the lord's unit card comes from the permission portrait
    assert_eq!(lord.unit_card_path, "ui\\units\\lord.png");
    assert_eq!(built.unit("u_inf").unwrap().unit_card_path, "ui\\units\\icons\\card_inf.png");
    // lord in heroes_agents with a commander parent: moved to commander
    let groups: Vec<(&str, &str)> = built.unit_groups.iter().map(|g| (g.key.as_str(), g.name.as_str())).collect();
    assert_eq!(groups, [("commander", "Commanders"), ("infantry", "infantry")]);
    // both units are permitted for f_b -> sc_b; the lord sorts first (caste), names resolved
    assert_eq!(built.groups.len(), 1);
    assert_eq!(built.groups[0].name, "Bees");
    let names: Vec<&str> = built.groups[0].units.iter().map(|u| u.name.as_str()).collect();
    assert_eq!(names, ["Warlord", "Spearmen"]);
    assert_eq!(built.groups[0].units[0].ui_group_key, "commander");
    // the faction colours: only f_b has three valid colours (decimal packed, bare hex, #hex)
    let ctx = built.unit("u_inf").unwrap().painter_variant_context.as_ref().unwrap();
    assert_eq!(ctx.faction_colours.as_ref().unwrap().len(), 1);
    let colour = &ctx.faction_colours.as_ref().unwrap()[0];
    assert_eq!((colour.primary.as_str(), colour.secondary.as_str(), colour.tertiary.as_str()), ("#ff0000", "#00ff00", "#0000ff"));
    assert_eq!(ctx.available_factions, ["f_b"]);
    let json = serde_json::to_value(lord).unwrap();
    assert!(json.get("mountName").is_none(), "undefined fields are omitted");
    assert_eq!(json["numMen"], 1);
    assert_eq!(json["baseEntity"]["walkSpeed"], 4.5);
    assert_eq!(serde_json::to_string(&json["baseEntity"]["hitPoints"]).unwrap(), "100");
}

#[test]
fn a_later_row_replaces_in_place_and_mods_win() {
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"], &[&["u_inf", "l_inf", "melee_infantry", "99", "g_inf"], &["u_mod", "l_mod", "hero", "1", "g_inf"]], Some("mods\\a.pack"));
    add(&mut raw, "land_units_tables", &["key", "man_entity", "category"], &[&["l_mod", "e_man", "hero"], &["l_inf", "e_man", "changed"]], Some("mods\\b.pack"));
    let built = build_with(&raw, &HashMap::new());
    let order: Vec<&str> = built.units.iter().map(|u| u.key.as_str()).collect();
    assert_eq!(order, ["u_inf", "u_lord", "u_mod"], "u_inf keeps its first position");
    assert_eq!(built.unit("u_inf").unwrap().num_men.0, 99.0);
    assert_eq!(built.unit("u_inf").unwrap().category, "changed");
    // origins: the mod row of the unit, then the land unit's mod overrides it
    let origins = origin_pack_paths(&raw);
    assert_eq!(origins.get("u_mod").map(String::as_str), Some("mods\\b.pack"));
    assert_eq!(origins.get("u_inf").map(String::as_str), Some("mods\\b.pack"));
    assert!(origins.get("u_lord").is_none());
    let unit = built.groups.iter().flat_map(|g| &g.units).find(|u| u.key == "u_mod").unwrap();
    assert_eq!(unit.origin_pack_path.as_deref(), Some("mods\\b.pack"));
    assert_eq!(unit.subculture_keys, ["__unassigned"]);
    assert_eq!(built.groups.last().unwrap().name, "Unassigned", "unassigned sorts last");
}

#[test]
fn abilities_attributes_and_icons() {
    let mut raw = base();
    add(&mut raw, "land_units_to_unit_abilites_junctions_tables", &["land_unit", "ability"], &[&["l_inf", "ab_b"], &["l_inf", "ab_a"], &["l_inf", "missing"]], None);
    add(&mut raw, "special_ability_groups_to_units_junctions_tables", &["unit", "ability_group"], &[&["u_inf", "grp"]], None);
    add(&mut raw, "special_ability_groups_to_unit_abilities_junctions_tables", &["special_ability_groups", "unit_special_abilities"], &[&["grp", "ab_spell"], &["grp", "ab_a"]], None);
    add(&mut raw, "unit_abilities_tables", &["key", "type", "source_type", "icon_name"], &[
        &["ab_a", "t", "s", "Icon_A"],
        &["ab_b", "t", "s", "icon_b.PNG"],
        &["ab_spell", "t", "s", ""],
    ], None);
    add(&mut raw, "unit_special_abilities_tables", &["key", "passive", "recharge_time", "miscast_chance", "active_time"], &[
        &["ab_a", "true", "30", "0.25", "0"],
        &["ab_b", "false", "0", "0", "5"],
    ], None);
    add(&mut raw, "special_ability_to_special_ability_phase_junctions_tables", &["special_ability", "phase"], &[&["ab_a", "p1"], &["ab_a", "p1"]], None);
    add(&mut raw, "special_ability_phases_tables", &["id", "fatigue_change_ratio"], &[&["p1", "-0.1"]], None);
    add(&mut raw, "special_ability_phase_stat_effects_tables", &["phase", "stat", "how", "value"], &[
        &["p1", "stat_armour", "add", "5.456"],
        &["p1", "scalar_speed", "add", "-10"],
        &["p1", "stat_melee_attack", "mult", "1.2"],
        &["p1", "stat_armour", "add", "7"],
        &["p1", "", "add", "1"],
    ], None);
    add(&mut raw, "ui_unit_stats_tables", &["key", "icon"], &[&["stat_armour", "UI/Unit Stats//Armour.png"], &["stat_unused", "x.png"], &["stat_melee_attack", ""]], None);
    add(&mut raw, "unit_abilities_to_additional_ui_effects_juncs_tables", &["ability", "effect"], &[&["ab_a", "e2"], &["ab_a", "e1"]], None);
    add(&mut raw, "unit_abilities_additional_ui_effects_tables", &["key", "sort_order", "effect_state"], &[&["e1", "1", "on"], &["e2", "2", ""]], None);
    add(&mut raw, "unit_attributes_to_groups_junctions_tables", &["attribute_group", "attribute"], &[&["ag", "fire"], &["ag", "cold"]], None);
    let loc: HashMap<&str, &str> = [
        ("unit_abilities_onscreen_name_ab_a", "Zeal"),
        ("unit_abilities_onscreen_name_ab_b", "Alpha {{tr:x}}"),
        ("ui_text_replacements_localised_text_x", "Beta"),
        ("unit_attributes_bullet_text_fire", "Fire||Burns||more"),
        ("unit_stat_localisations_onscreen_name_stat_armour", "Armour"),
        ("unit_abilities_additional_ui_effects_localised_text_e1", "Effect one"),
    ]
    .into();
    let built = build_with(&raw, &loc);
    let inf = built.unit("u_inf").unwrap();
    let names: Vec<(&str, bool)> = inf.abilities.iter().map(|a| (a.tooltip.name.as_str(), a.is_spell)).collect();
    // sorted by name; ab_a is in both the direct and the spell list -> spell; missing is dropped
    assert_eq!(names, [("ab_spell", true), ("Alpha Beta", false), ("Zeal", true)]);
    let zeal = inf.abilities.iter().find(|a| a.key == "ab_a").unwrap();
    assert!(zeal.passive);
    assert_eq!(zeal.tooltip.icon_path.as_deref(), Some("ui\\battle ui\\ability_icons\\icon_a.png"));
    assert_eq!(zeal.tooltip.stats.cooldown.map(|n| n.0), Some(30.0));
    assert_eq!(zeal.tooltip.stats.miscast_chance.map(|n| n.0), Some(25.0));
    assert!(zeal.tooltip.stats.duration.is_none());
    let bonuses: Vec<(&str, &str, f64)> =
        zeal.tooltip.bonuses.iter().map(|b| (b.label.as_str(), b.value_text.as_str(), b.numeric_value.0)).collect();
    assert_eq!(
        bonuses,
        [("Armour", "+7", 7.0), ("scalar_speed", "-10%", -10.0), ("stat_melee_attack", "+20%", 20.0), ("Vigour per second", "-10%", -10.0)],
        "the later duplicate row replaces in place; mult is a percentage; scalar_ adds %"
    );
    assert_eq!(zeal.tooltip.bonuses[0].icon_path.as_deref(), Some("ui\\unit stats\\armour.png"));
    assert!(!zeal.tooltip.bonuses[3].is_positive);
    let effects: Vec<&str> = zeal.tooltip.additional_ui_effects.iter().map(|e| e.text.as_str()).collect();
    assert_eq!(effects, ["Effect one", "e2"]);
    assert_eq!(zeal.tooltip.additional_ui_effects[1].effect_state, None);
    let attributes: Vec<(&str, &str, &str)> =
        inf.attributes.iter().map(|a| (a.name.as_str(), a.description.as_str(), a.key.as_str())).collect();
    assert_eq!(attributes, [("cold", "", "cold"), ("Fire", "Burns||more", "fire")]);
    assert_eq!(
        built.icon_paths[built.unit_index["u_inf"]],
        [
            "ui\\battle ui\\ability_icons\\icon_b.png",
            "ui\\battle ui\\ability_icons\\icon_a.png",
            "ui\\battle ui\\ability_icons\\cold.png",
            "ui\\battle ui\\ability_icons\\fire.png",
        ]
    );
    // only the stats some unit uses are kept: the fixed list plus the phase effect stats
    let paths: Vec<(&str, &str)> = built.constants.stat_icon_paths.0.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(paths, [("stat_armour", "ui\\unit stats\\armour.png")]);
}

fn visual_raw() -> RawUnits {
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"], &[
        &["u_cannon", "l_cannon", "melee_infantry", "3", "g_inf"],
        &["u_dummy", "l_dummy", "melee_infantry", "5", "g_inf"],
        &["u_rider", "l_rider", "lord", "1", "g_lord"],
    ], None);
    add(&mut raw, "land_units_tables", &["key", "man_entity", "mount", "engine", "num_mounts"], &[
        &["l_cannon", "e_man", "", "eng", "0"],
        &["l_dummy", "e_man", "m_dummy", "", "2"],
        &["l_rider", "e_man", "m1", "", "1"],
    ], None);
    add(&mut raw, "battlefield_engines_tables", &["key", "variant", "model", "tech_folder", "rider_attachment_point", "gun_animation_table"], &[
        &["eng", "v_eng", "", "units/cannon/tech", " ap_gun ", "gat"],
    ], None);
    add(&mut raw, "mounts_tables", &["key", "entity", "variant"], &[&["m_dummy", "e_horse", "v_dummy"]], None);
    add(&mut raw, "variants_tables", &["variant_name", "variant_filename", "tech_folder", "scale"], &[
        &["v_eng", "cannon_vmd", "", "2"],
        &["v_dummy", "dummy_variant", "", ""],
        &["v_crew", "crew_vmd", "", ""],
        &["v_other", "dummy_x", "", ""],
    ], None);
    add(&mut raw, "unit_variants_tables", &["unit", "variant", "faction", "unit_card"], &[
        &["l_cannon", "v_other", "", ""],
        &["l_dummy", "v_man", "", ""],
        &["l_rider", "v_man", "", ""],
    ], None);
    add(&mut raw, "battle_personalities_tables", &["key", "variant", "man_animations_table"], &[&["bp", "v_crew", " tbl "], &["bp2", "v_other", ""]], None);
    add(&mut raw, "land_units_to_battle_personalities_junctions_tables", &["land_unit", "battle_personality", "riders_attachment_point"], &[
        &["l_cannon", "bp", "ap_seat_1"],
        &["l_cannon", "bp", "ap_seat_2"],
        &["l_cannon", "bp2", "ap_prop"],
    ], None);
    add(&mut raw, "units_custom_battle_mounts_tables", &["mounted_unit", "base_unit"], &[&["u_rider", "u_lord"]], None);
    raw
}

#[test]
fn visual_parts_engines_riders_and_the_mount_group() {
    let raw = visual_raw();
    let loc: HashMap<&str, &str> = [("units_custom_battle_mounts_mount_name_u_lordu_rider", "Warhorse")].into();
    let built = build_with(&raw, &loc);

    let cannon = built.unit("u_cannon").unwrap();
    let roles: Vec<(&str, &str)> = cannon.visual_parts.iter().map(|p| (p.role.as_str(), p.variant_mesh_path.as_str())).collect();
    assert_eq!(
        roles,
        [
            ("crew", "variantmeshes\\variantmeshdefinitions\\crew_vmd.variantmeshdefinition"),
            ("engine", "variantmeshes\\variantmeshdefinitions\\cannon_vmd.variantmeshdefinition"),
        ],
        "seat crew replaces the placeholder man vmd; the prop rider is skipped"
    );
    assert_eq!(cannon.visual_parts[0].count.map(|n| n.0), Some(2.0));
    assert_eq!(cannon.visual_parts[0].animation_table.as_deref(), Some("tbl"));
    let engine = &cannon.visual_parts[1];
    assert_eq!(engine.rider_attachment_point.as_deref(), Some("ap_gun"));
    assert_eq!(engine.scale.map(|n| n.0), Some(2.0));
    assert_eq!(engine.engine_riders.as_ref().unwrap().len(), 2);
    assert_eq!(
        engine.tech_anim_paths.as_deref().unwrap(),
        [
            "units\\cannon\\tech\\cannon_vmd.anim",
            "units\\cannon\\tech\\cannon_01.anim",
            "units\\cannon\\tech\\cannon.anim",
        ]
    );
    assert!(cannon.painter_variant_context.is_none(), "the man vmd is a placeholder");
    assert_eq!(cannon.variant_mesh_path.as_deref(), Some("variantmeshes\\variantmeshdefinitions\\crew_vmd.variantmeshdefinition"));

    // a dummy mount vmd is no mount part
    let dummy = built.unit("u_dummy").unwrap();
    assert_eq!(dummy.visual_parts.len(), 1);
    assert_eq!(dummy.visual_parts[0].count.map(|n| n.0), Some(5.0));

    // a ridden mount
    let rider = built.unit("u_rider").unwrap();
    let roles: Vec<&str> = rider.visual_parts.iter().map(|p| p.role.as_str()).collect();
    assert_eq!(roles, ["rider", "mount"]);
    assert_eq!(rider.visual_parts[1].scale.map(|n| n.0), Some(1.5));
    assert_eq!(rider.visual_parts[1].animation_table.as_deref(), Some("horse_anim"));
    assert!(rider.visual_parts[1].tech_anim_paths.is_none(), "a vmd gets no model directory guess and the folder is empty");
    assert_eq!(rider.mount_name.as_deref(), Some("Warhorse"));
    assert_eq!(rider.mount_base_unit.as_deref(), Some("u_lord"));

    // the parts record: the cannon (two parts), the rider (mount group) and its base unit; keyed by land unit
    let parts = unit_parts(&built);
    let keys: Vec<&str> = parts.0.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["l_lord", "l_cannon", "l_rider"]);
    let lord = &parts.0[0].1;
    assert_eq!(lord.mount_group.as_deref(), Some("l_lord"), "a base unit groups with itself");
    let profiles: Vec<&str> = lord.parts.iter().map(|p| p.animation_profile.as_str()).collect();
    assert_eq!(profiles, ["rider", "ground"]);
    assert_eq!(parts.0[2].1.mount_group.as_deref(), Some("l_lord"));
    assert_eq!(parts.0[2].1.mount_name.as_deref(), Some("Warhorse"));
    let json = serde_json::to_value(&parts).unwrap();
    assert_eq!(json["l_cannon"]["parts"][1]["animationProfile"], "ground");
    assert!(json["l_cannon"].get("mountGroup").is_none());

    // a flying mount: the mount part flies, the rider on it uses the flying rider family
    let mut raw = base();
    add(&mut raw, "battle_entities_tables", &["key", "type", "fly_speed"], &[&["e_horse", "horse", "7"]], None);
    let built = build_with(&raw, &HashMap::new());
    let lord = built.unit("u_lord").unwrap();
    let profiles: Vec<&str> = lord.visual_parts.iter().map(|p| super::parts::part_animation_profile(p, lord)).collect();
    assert_eq!(profiles, ["riderFlying", "flying"]);
}

#[test]
fn character_experience_keeps_the_last_row_of_a_key_in_table_order() {
    let mut raw = RawUnits::default();
    add(&mut raw, "character_experience_skill_tiers_tables", &["agent_key", "skill_rank", "experience_threshold", "optional_campaign_key", "for_army", "for_navy"], &[
        &["general", "1", "100", "", "true", "false"],
        &["colonel", "2", "300", " Main ", "0", "0"],
        &["General", "1", "150", "", "1", "0"],
        &["x", "-1", "1", "", "0", "0"],
        &["x", "2", "-5", "", "0", "0"],
        &["x", "1.5", "5", "", "0", "0"],
        &["", "0", "0", "", "0", "0"],
    ], None);
    add(&mut raw, "faction_agent_permitted_subtypes_tables", &["faction", "agent", "subtype", "mod_disabled"], &[
        &["f", "general", "s1", "false"],
        &["f", "general", "s2", "true"],
        &["F", "general", "S1", "false"],
        &["", "general", "s3", "false"],
    ], None);
    let built = build_with(&raw, &HashMap::new());
    let tiers: Vec<(&str, f64, f64, Option<&str>)> = built
        .character_experience
        .tiers
        .iter()
        .map(|t| (t.agent_key.as_str(), t.rank.0, t.experience_threshold.0, t.campaign_key.as_deref()))
        .collect();
    assert_eq!(tiers, [("colonel", 2.0, 300.0, Some("Main")), ("General", 1.0, 150.0, None), ("", 0.0, 0.0, None)]);
    assert!(built.character_experience.tiers[1].for_army);
    let permitted: Vec<(&str, &str)> =
        built.character_experience.permitted_subtypes.iter().map(|p| (p.faction.as_str(), p.subtype.as_str())).collect();
    assert_eq!(permitted, [("F", "S1")], "s1's later row replaces; s2 is disabled; a blank faction is dropped");
}

#[test]
fn constants_lord_options_and_agent_subtype_units() {
    let mut raw = base();
    add(&mut raw, "unit_experience_bonuses_tables", &["stat", "growth_rate", "growth_scalar"], &[&["a", "1", "2"], &["a", "3", "4"]], None);
    add(&mut raw, "unit_stats_land_experience_bonuses_tables", &["xp_level", "fatigue", "mp_fixed_cost", "mp_experience_cost_multiplier"], &[&["3", "0.5", "10", "0"]], None);
    add(&mut raw, "unit_stat_to_size_scaling_values_tables", &["stat", "size", "single_entity_value", "multi_entity_value"], &[&["s", "large", "0", "2"]], None);
    add(&mut raw, "unit_fatigue_effects_tables", &["fatigue_level", "stat", "value"], &[&["threshold_tired", "stat_a", "-5"], &["threshold_tired", "stat_a", "-6"], &["threshold_fresh", "stat_b", "1"]], None);
    add(&mut raw, "_kv_morale_tables", &["key", "value"], &[&["ume_concerned_tired", "-3"]], None);
    add(&mut raw, "agent_subtypes_tables", &["key", "associated_unit_override"], &[
        &["Sub_Z", "u_lord"],
        &["sub_a", "u_inf"],
        &["sub_none", "nope"],
    ], None);
    add(&mut raw, "agent_subtype_subculture_overrides_tables", &["subtype", "subculture", "associated_unit_override"], &[
        &["sub_a", "sc_b", "u_lord"],
        &["sub_a", "sc_x", "u_inf"],
        &["sub_none", "sc_b", "u_inf"],
    ], None);
    let loc: HashMap<&str, &str> = [("agent_subtypes_onscreen_name_Sub_Z", "Zed"), ("agent_subtypes_onscreen_name_override_sub_a", "Able")].into();
    let built = build_with(&raw, &loc);
    let c = &built.constants;
    assert_eq!(c.experience_bonuses.len(), 1);
    assert_eq!(c.experience_bonuses[0].growth_rate.0, 3.0);
    assert_eq!(c.rank_bonuses[0].multiplayer_cost_multiplier.0, 1.0, "0 falls back to 1");
    assert_eq!(c.size_scaling[0].single_entity_value.0, 1.0);
    assert_eq!(c.size_scaling[0].multi_entity_value.0, 2.0);
    let fatigue = serde_json::to_string(&c.fatigue_effects).unwrap();
    assert_eq!(fatigue, r#"{"threshold_tired":{"stat_a":-6},"threshold_fresh":{"stat_b":1}}"#);
    let morale = serde_json::to_string(&c.fatigue_morale).unwrap();
    assert_eq!(morale, r#"{"threshold_fresh":0,"threshold_active":0,"threshold_winded":0,"threshold_tired":-3,"threshold_very_tired":0,"threshold_exhausted":0}"#);
    // lord options: sub_a has a lord override for sc_b; sub_none's only override is not a lord; sorted by name
    let options: Vec<(&str, &str, &str)> = built.lord_options.iter().map(|o| (o.subtype.as_str(), o.name.as_str(), o.associated_unit.as_str())).collect();
    assert_eq!(options, [("sub_a", "Able", "u_lord"), ("Sub_Z", "Zed", "u_lord")]);
    assert_eq!(built.lord_options[0].subculture_keys, ["sc_b"]);
    let by: &serde_json::Value = &serde_json::to_value(&built.lord_options[0].associated_unit_by_subculture).unwrap();
    assert_eq!(by, &serde_json::json!({"sc_b": "u_lord"}));
    // agent subtype units: keyed by the lower cased subtype; every override whose unit exists
    let json = serde_json::to_value(&built.agent_subtype_units).unwrap();
    assert_eq!(json["sub_z"], serde_json::json!({"associatedUnit": "u_lord"}));
    assert_eq!(
        json["sub_a"],
        serde_json::json!({"associatedUnit": "u_inf", "associatedUnitBySubculture": {"sc_b": "u_lord", "sc_x": "u_inf"}})
    );
    assert_eq!(json["sub_none"], serde_json::json!({"associatedUnit": "u_inf", "associatedUnitBySubculture": {"sc_b": "u_inf"}}));
}

#[test]
fn js_text_helpers() {
    assert_eq!(strip_game_markup("[[b]]Bold[[/B]] [[col:red]]c[[/col]][[i]]i[[/i]] [[img:x]][[/img]]a\\nb  "), "Bold ci a\nb");
    assert_eq!(strip_game_markup("[[colx]]keep[[col:]]"), "[[colx]]keep[[col:]]");
    let get = |k: &str| (k == "ui_text_replacements_localised_text_t").then(|| "[[b]]T[[/b]]".to_string());
    assert_eq!(resolve_game_text("a {{tr:t}} b", &get), "a T b");
    assert_eq!(resolve_game_text("", &get), "");
    assert_eq!(tech_anim_paths("a\\b.WSMODEL", "").unwrap(), ["a\\tech\\b.anim"]);
    assert!(tech_anim_paths("a.wsmodel", "").is_none());
    assert!(tech_anim_paths("a\\b.variantmeshdefinition", "").is_none());
    assert_eq!(tech_anim_paths("a\\b.variantmeshdefinition", "X\\Owner\\Tech\\").unwrap(), ["x\\owner\\tech\\b.anim", "x\\owner\\tech\\owner_01.anim", "x\\owner\\tech\\owner.anim"]);
    // numbers serialise like JSON.stringify
    assert_eq!(serde_json::to_string(&[super::Num(3.0), super::Num(0.5), super::Num(f64::NAN), super::Num(-0.0)]).unwrap(), "[3,0.5,null,0]");
}

fn key(mtime: f64) -> CoreKey {
    CoreKey::new("wh3", "1.0.0", "abcd", &[PackIdentity { key: "k:\\db.pack".into(), size: 10, mtime_ms: mtime }])
}

#[test]
fn the_core_cache_hits_and_misses() {
    let core = base();
    let dir = std::env::temp_dir().join(format!("whmm-units-core-{}", std::process::id()));
    let path = dir.join("core.bin").to_string_lossy().into_owned();
    cache::save(&path, &key(5.5), &core).unwrap();
    let back = cache::load(&path, &key(5.5)).expect("hit");
    let again = build_with(&back, &HashMap::new());
    assert_eq!(serde_json::to_string(&again.units).unwrap(), serde_json::to_string(&build_with(&core, &HashMap::new()).units).unwrap());
    assert!(cache::load(&path, &key(6.0)).is_none(), "a changed pack mtime");
    let mut other = key(5.5);
    other.schema_hash = "x".into();
    assert!(cache::load(&path, &other).is_none(), "a changed schema");
    let mut other = key(5.5);
    other.app_version = "2".into();
    assert!(cache::load(&path, &other).is_none(), "a changed app version");
    let mut other = key(5.5);
    other.game = "wh2".into();
    assert!(cache::load(&path, &other).is_none(), "a changed game");
    let mut other = key(5.5);
    other.packs[0].size = 11;
    assert!(cache::load(&path, &other).is_none(), "a changed pack size");
    let mut other = key(5.5);
    other.packs[0].key = "k:\\other.pack".into();
    assert!(cache::load(&path, &other).is_none(), "another pack");
    let mut other = key(5.5);
    other.packs.push(other.packs[0].clone());
    assert!(cache::load(&path, &other).is_none(), "another pack list");
    std::fs::write(&path, b"garbage").unwrap();
    assert!(cache::load(&path, &key(5.5)).is_none(), "a corrupt file");
    assert!(cache::load(&dir.join("missing.bin").to_string_lossy(), &key(5.5)).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn units_with_the_same_faction_colours_share_one_list_in_memory_and_in_the_model_cache() {
    use super::model_cache;
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"], &[&["u_twin", "l_inf", "melee_infantry", "99", "g_inf"]], None);
    let built = build_with(&raw, &HashMap::new());
    let list = |unit: &UnitModel| unit.painter_variant_context.as_ref().and_then(|c| c.faction_colours.clone());
    let first = list(built.unit("u_inf").unwrap()).expect("colours");
    let twin = list(built.unit("u_twin").unwrap()).expect("colours");
    assert!(std::sync::Arc::ptr_eq(&first, &twin));

    let dir = std::env::temp_dir().join(format!("whmm-units-colours-{}", std::process::id()));
    let path = dir.join("model.bin").to_string_lossy().into_owned();
    model_cache::save(&path, "sig", "1.0.0", &built, &unit_parts(&built), &[], &[]).unwrap();
    let hit = model_cache::load(&path, "sig", "1.0.0").expect("hit");
    let cached = |key: &str| hit.units.get(built.unit_index[key]).unwrap();
    assert!(std::sync::Arc::ptr_eq(&list(&cached("u_inf")).unwrap(), &list(&cached("u_twin")).unwrap()));
    for (i, unit) in built.units.iter().enumerate() {
        assert_eq!(serde_json::to_string(&hit.units.get(i).unwrap()).unwrap(), serde_json::to_string(unit).unwrap());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_model_cache_round_trips_lazily_and_misses() {
    use super::model_cache::{self, StatIcon};
    let loc: HashMap<&str, &str> = [("units_custom_battle_mounts_mount_name_u_lordu_rider", "Warhorse")].into();
    let built = build_with(&visual_raw(), &loc);
    let parts = unit_parts(&built);
    assert!(!parts.0.is_empty());
    let dir = std::env::temp_dir().join(format!("whmm-units-model-{}", std::process::id()));
    let path = dir.join("model.bin").to_string_lossy().into_owned();
    let plan = vec![crate::icons::IconLoad { path: "ui\\a.png".into(), pack_path: "p.pack".into() }];
    let icons = vec![StatIcon { path: "ui\\a.png".into(), bytes: vec![1, 2, 3].into() }];
    model_cache::save(&path, "sig", "1.0.0", &built, &parts, &plan, &icons).unwrap();
    let hit = model_cache::load(&path, "sig", "1.0.0").expect("hit");
    assert_eq!(hit.units.len(), built.units.len());
    assert!(hit.built.units.is_empty(), "units stay packed");
    assert_eq!(hit.built.unit_index, built.unit_index);
    for (i, unit) in built.units.iter().enumerate() {
        assert_eq!(serde_json::to_string(&hit.units.get(i).unwrap()).unwrap(), serde_json::to_string(unit).unwrap());
    }
    assert_eq!(serde_json::to_string(&hit.parts).unwrap(), serde_json::to_string(&parts).unwrap());
    assert_eq!(serde_json::to_string(&hit.built.groups).unwrap(), serde_json::to_string(&built.groups).unwrap());
    assert_eq!(serde_json::to_string(&hit.built.constants).unwrap(), serde_json::to_string(&built.constants).unwrap());
    assert_eq!(hit.built.icon_paths, built.icon_paths);
    assert_eq!(hit.icon_load_plan, plan);
    assert_eq!(hit.stat_icons, icons);
    assert!(model_cache::load(&path, "other", "1.0.0").is_none(), "another signature");
    assert!(model_cache::load(&path, "sig", "2.0.0").is_none(), "another app version");
    let good = std::fs::read(&path).unwrap();
    for cut in [0, 3, 40, good.len() / 2, good.len() - 1] {
        std::fs::write(&path, &good[..cut]).unwrap();
        assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "truncated at {cut}");
    }
    std::fs::write(&path, b"garbage garbage garbage").unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "garbage");
    assert!(model_cache::load(&dir.join("missing.bin").to_string_lossy(), "sig", "1.0.0").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------------------------------------------
// Per mod variants

const MOD_A: &str = "mods\\a.pack";
const MOD_B: &str = "mods\\b.pack";

fn source(raw: RawUnits) -> VariantSource {
    let mods = [MOD_A, MOD_B].map(|m| (m.to_string(), HashMap::new()));
    VariantSource::new(raw, mods.into())
}

fn variants(source: &VariantSource, unit: &str) -> UnitVariants {
    source.variants(unit, &|_| None).unwrap_or_else(|| panic!("no unit {unit}"))
}

fn num_men(v: &Variant) -> Option<f64> {
    v.unit.as_ref().map(|u| u.num_men.0)
}

/// `u_w` with a weapon of its own, so that a mod can change the weapon alone.
fn armed() -> RawUnits {
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "num_men"], &[&["u_w", "l_w", "10"]], None);
    add(&mut raw, "land_units_tables", &["key", "man_entity", "primary_melee_weapon"], &[&["l_w", "e_man", "w1"]], None);
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["w1", "20"]], None);
    raw
}

#[test]
fn two_mods_on_one_stat() {
    let mut raw = base();
    for (men, origin) in [("50", MOD_A), ("60", MOD_B)] {
        add(&mut raw, "main_units_tables", &["unit", "land_unit", "num_men"], &[&["u_inf", "l_inf", men]], Some(origin));
    }
    let v = variants(&source(raw), "u_inf");
    assert_eq!(num_men(&v.vanilla), Some(40.0));
    let seen: Vec<_> = v.mods.iter().map(|m| (m.path.as_str(), num_men(&m.alone), num_men(&m.step))).collect();
    assert_eq!(seen, [(MOD_A, Some(50.0), Some(50.0)), (MOD_B, Some(60.0), Some(60.0))]);
}

#[test]
fn a_mod_that_changes_a_shared_weapon_counts_and_an_unrelated_one_does_not() {
    let mut raw = armed();
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["w1", "35"]], Some(MOD_A));
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["other", "1"]], Some(MOD_B));
    let v = variants(&source(raw), "u_w");
    assert_eq!(v.vanilla.unit.as_ref().unwrap().melee_weapon.base_damage.0, 20.0);
    assert_eq!(v.mods.len(), 1, "mod b has no row the unit reaches");
    assert_eq!(v.mods[0].alone.unit.as_ref().unwrap().melee_weapon.base_damage.0, 35.0);
    assert_eq!(v.mods[0].alone.missing_data, None);
}

#[test]
fn a_unit_a_mod_adds() {
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "num_men"], &[&["u_new", "l_new", "5"]], Some(MOD_A));
    add(&mut raw, "land_units_tables", &["key", "man_entity"], &[&["l_new", "e_man"]], Some(MOD_A));
    add(&mut raw, "battle_entities_tables", &["key", "hit_points"], &[&["e_man", "200"]], Some(MOD_B));
    let v = variants(&source(raw), "u_new");
    assert!(v.vanilla.unit.is_none());
    assert_eq!(num_men(&v.mods[0].alone), Some(5.0));
    assert!(v.mods[1].alone.unit.is_none(), "the unit does not exist with mod b alone");
    assert_eq!(v.mods[1].alone.missing_data, None);
    assert_eq!(v.mods[1].step.unit.as_ref().unwrap().base_entity.hit_points.0, 200.0);
    assert!(source(base()).variants("nope", &|_| None).is_none());
}

#[test]
fn a_submod_without_the_mod_it_builds_on_reports_missing_data() {
    let mut raw = armed();
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["w_a", "50"]], Some(MOD_A));
    add(&mut raw, "land_units_tables", &["key", "man_entity", "primary_melee_weapon"], &[&["l_w", "e_man", "w_a"]], Some(MOD_B));
    let v = variants(&source(raw), "u_w");
    let by_path = |path: &str| v.mods.iter().find(|m| m.path == path).unwrap();
    // mod a only adds the weapon, which the unit does not name without mod b
    assert_eq!(by_path(MOD_A).alone.missing_data, None);
    assert_eq!(by_path(MOD_B).alone.missing_data, Some(true));
    assert_eq!(by_path(MOD_B).step.unit.as_ref().unwrap().melee_weapon.base_damage.0, 50.0);
    assert_eq!(v.vanilla.missing_data, None);
}

#[test]
fn variant_texts_are_those_of_the_variants_packs() {
    let mut raw = base();
    add(&mut raw, "main_units_tables", &["unit", "land_unit"], &[&["u_inf", "l_inf"]], Some(MOD_A));
    let text = |name: &str| HashMap::from([("land_units_onscreen_name_l_inf".to_string(), name.to_string())]);
    let source = VariantSource::new(raw, vec![(MOD_A.to_string(), text("From A"))]);
    let v = source.variants("u_inf", &|_| Some("Vanilla".into())).unwrap();
    assert_eq!(v.vanilla.unit.unwrap().name, "Vanilla");
    assert_eq!(v.mods[0].alone.unit.as_ref().unwrap().name, "From A");
}

/// Every unit of the build of `raw` comes out the same from its slice (the painter context and the visual parts,
/// which the variants drop, aside).
fn assert_slices_match(raw: RawUnits) {
    let get = |_: &str| None;
    let full = build(&raw, &get, &HashMap::new());
    let keys: Vec<String> = full.units.iter().map(|u| u.key.clone()).collect();
    assert!(!keys.is_empty());
    let source = source(raw);
    for key in keys {
        let sliced = build(&source.slice(&key), &get, &HashMap::new());
        let json = |built: &Built| {
            let mut unit = built.unit(&key).unwrap().clone();
            unit.painter_variant_context = None;
            unit.visual_parts = Vec::new();
            serde_json::to_value(unit).unwrap()
        };
        assert_eq!(json(&sliced), json(&full), "{key}");
        let constants = |built: &Built| {
            let mut constants = built.constants.clone();
            constants.stat_icon_paths.0.clear();
            serde_json::to_value(constants).unwrap()
        };
        assert_eq!(constants(&sliced), constants(&full), "{key}");
    }
}

#[test]
fn the_slice_build_equals_the_full_build() {
    assert_slices_match(base());
    assert_slices_match(visual_raw());
    let mut raw = armed();
    add(&mut raw, "land_units_to_unit_abilites_junctions_tables", &["land_unit", "ability"], &[&["l_w", "ab"]], None);
    add(&mut raw, "special_ability_groups_to_units_junctions_tables", &["unit", "ability_group"], &[&["u_w", "grp"]], Some(MOD_A));
    add(&mut raw, "special_ability_groups_to_unit_abilities_junctions_tables", &["special_ability_groups", "unit_special_abilities"], &[&["grp", "spell"]], None);
    add(&mut raw, "unit_abilities_tables", &["key", "icon_name"], &[&["ab", "a"], &["spell", "s"]], None);
    add(&mut raw, "special_ability_to_special_ability_phase_junctions_tables", &["special_ability", "phase"], &[&["ab", "p"]], None);
    add(&mut raw, "special_ability_phases_tables", &["id", "fatigue_change_ratio"], &[&["p", "1"]], Some(MOD_B));
    add(&mut raw, "special_ability_phase_stat_effects_tables", &["phase", "stat", "how", "value"], &[&["p", "stat_armour", "add", "5"]], None);
    add(&mut raw, "ui_unit_stats_tables", &["key", "icon"], &[&["stat_armour", "armour.png"]], None);
    add(&mut raw, "unit_abilities_to_additional_ui_effects_juncs_tables", &["ability", "effect"], &[&["ab", "fx"]], None);
    add(&mut raw, "unit_abilities_additional_ui_effects_tables", &["key", "sort_order"], &[&["fx", "1"]], None);
    add(&mut raw, "unit_experience_bonuses_tables", &["stat", "growth_rate"], &[&["stat_morale", "1"]], Some(MOD_A));
    assert_slices_match(raw);
}

fn change(added_by: Option<&str>, modified_by: &[&str]) -> ModChange {
    ModChange { added_by: added_by.map(str::to_string), modified_by: modified_by.iter().map(|m| m.to_string()).collect() }
}

fn changes_of(raw: &RawUnits) -> HashMap<String, ModChange> {
    mod_changes(raw, &[MOD_A, MOD_B])
}

#[test]
fn mod_changes_lists_new_units_and_who_else_changes_them() {
    let mut raw = base();
    assert!(changes_of(&raw).is_empty(), "no mod rows");
    add(&mut raw, "main_units_tables", &["unit", "land_unit"], &[&["u_new", "l_new"]], Some(MOD_A));
    add(&mut raw, "land_units_tables", &["key", "man_entity", "primary_melee_weapon"], &[&["l_new", "e_man", "w_new"]], Some(MOD_A));
    assert_eq!(changes_of(&raw), HashMap::from([("u_new".to_string(), change(Some(MOD_A), &[]))]));
    // a submod changes a weapon of the new unit
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["w_new", "9"]], Some(MOD_B));
    assert_eq!(changes_of(&raw)["u_new"], change(Some(MOD_A), &[MOD_B]));

    let mut built = build_with(&raw, &HashMap::new());
    mark_mod_changes(&mut built, &raw, &[MOD_A, MOD_B]);
    let units: Vec<_> = built.groups.iter().flat_map(|g| &g.units).collect();
    let new = units.iter().find(|u| u.key == "u_new").unwrap();
    assert_eq!((new.added_by.as_deref(), new.modified_by.as_slice()), (Some(MOD_A), [MOD_B.to_string()].as_slice()));
    let old = serde_json::to_value(units.iter().find(|u| u.key == "u_inf").unwrap()).unwrap();
    assert!(old.get("addedBy").is_none() && old.get("modifiedBy").is_none(), "omitted when empty");
}

#[test]
fn mod_changes_follows_direct_and_shared_rows_but_not_copies_or_looks() {
    let mut raw = armed();
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "num_men"], &[&["u_w2", "l_w", "10"]], None);
    // a copy of a vanilla row, with its columns in another order, and changes of looks, permissions and global rows
    add(&mut raw, "main_units_tables", &["num_men", "land_unit", "unit"], &[&["10", "l_w", "u_w"]], Some(MOD_A));
    add(&mut raw, "variants_tables", &["variant_name", "scale"], &[&["v_man", "2"]], Some(MOD_A));
    add(&mut raw, "unit_variants_tables", &["unit", "variant"], &[&["l_w", "v_man"]], Some(MOD_A));
    add(&mut raw, "units_custom_battle_permissions_tables", &["unit", "faction"], &[&["u_w", "f_a"]], Some(MOD_A));
    add(&mut raw, "unit_experience_bonuses_tables", &["stat", "growth_rate"], &[&["stat_morale", "1"]], Some(MOD_A));
    assert!(changes_of(&raw).is_empty(), "{:?}", changes_of(&raw));

    // a shared weapon changes both units that use it
    add(&mut raw, "melee_weapons_tables", &["key", "damage"], &[&["w1", "35"]], Some(MOD_B));
    let both = [("u_w", change(None, &[MOD_B])), ("u_w2", change(None, &[MOD_B]))].map(|(k, c)| (k.to_string(), c));
    assert_eq!(changes_of(&raw), HashMap::from(both));

    // a direct edit of one unit, by a mod applied before the weapon's
    add(&mut raw, "main_units_tables", &["unit", "land_unit", "num_men"], &[&["u_inf", "l_inf", "50"]], Some(MOD_A));
    assert_eq!(changes_of(&raw)["u_inf"], change(None, &[MOD_A]));
}
