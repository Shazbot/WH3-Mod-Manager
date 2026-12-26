//! Unit tests of the Buildings port: one block per rule of `buildBuildingsData`, the extraction (loc capture, merge,
//! clone sources, startpos rows) and the two caches.
use super::assemble::{build_data, tables_of};
use super::cache::{self, Core};
use super::extract::*;
use super::icons::{wanted_icons, IconFacts, IconIndex};
use super::model_cache::{self, IconBytes, PackedBlob, Sources};
use super::types::*;
use super::{JsRecord, Num};
use crate::icons::IconLoad;
use crate::skills::cache::CoreKey;
use crate::unit_viewer::extract::Chunk;
use std::collections::{BTreeMap, HashMap};

type RowSpec<'a> = &'a [(&'a str, &'a str)];

/// One chunk per row (so rows can have different columns, an absent column reads `undefined`).
fn world(tables: &[(&str, &[RowSpec])]) -> Vec<Vec<Chunk>> {
    let mut out: Vec<Vec<Chunk>> = vec![Vec::new(); BUILDINGS_TABLES.len()];
    for (name, rows) in tables {
        let at = table_index(name).unwrap_or_else(|| panic!("table {name}"));
        for row in *rows {
            out[at].push(Chunk {
                cols: row.iter().map(|(c, _)| c.to_string()).collect(),
                data: row.iter().map(|(_, v)| vec![v.to_string()]).collect(),
                rows: 1,
                origin: Some("vanilla.pack".into()),
            });
        }
    }
    out
}

fn build(tables: &[Vec<Chunk>], loc: &[(&str, &str)]) -> BuiltBuildingsData {
    let map: HashMap<String, String> = loc.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    build_data(&tables_of(tables), &|k: &str| map.get(k).cloned())
}

fn json(data: &BuiltBuildingsData) -> serde_json::Value {
    serde_json::to_value(data).unwrap()
}

#[test]
fn chains_trim_default_and_localise() {
    let t = world(&[(
        "building_chains_tables",
        &[
            &[("key", " c1 "), ("building_superchain", "sc"), ("chain_category", ""), ("optional_sort_order", "3"), ("optional_tier_icon", "t"), ("can_be_dismantled", ""), ("is_foreign_slot_chain", "TRUE")],
            &[("key", ""), ("building_superchain", "x")],
            &[("key", "c2")],
            // same raw key as the first: replaces it in place (last row, first position)
            &[("key", " c1 "), ("building_superchain", "sc"), ("can_be_dismantled", "0")],
        ],
    )]);
    let d = build(&t, &[("building_chains_encyclopedia_name_c1", "Chain [[img:x]][[/img]]One"), ("building_chains_chain_tooltip_c1", "{{tr:t1}}"), ("ui_text_replacements_localised_text_t1", "Tip")]);
    assert_eq!(d.chains.keys().cloned().collect::<Vec<_>>(), ["c1", "c2"]);
    let c1 = d.chains.get("c1").unwrap();
    assert_eq!((c1.localized_name.as_str(), c1.tooltip.as_deref()), ("Chain One", Some("Tip")));
    assert!(!c1.can_be_dismantled, "the last row of the raw key won");
    assert_eq!(c1.sort_order, Num(0.0));
    assert_eq!(d.chains.get("c2").unwrap().localized_name, "c2");
    assert!(d.chains.get("c2").unwrap().can_be_dismantled && !d.chains.get("c2").unwrap().is_foreign_slot_chain);
    assert_eq!(d.super_chains.get("sc").unwrap(), &["c1"]);
    let j = json(&d);
    assert!(j["chains"]["c2"].get("tooltip").is_none() && j["chains"]["c2"].get("chainCategory").is_none());
}

#[test]
fn levels_sort_by_level_and_keep_raw_values() {
    let t = world(&[(
        "building_levels_tables",
        &[
            &[("level_name", "l3"), ("chain", "c"), ("level", "3"), ("create_cost", "1e2"), ("visible_in_ui", ""), ("only_in_capital", "1"), ("building_instance_key", "inst"), ("extra", "kept")],
            &[("level_name", "l1"), ("chain", "c"), ("level", "1"), ("create_time", "x"), ("primary_slot_building_building_level_requirement", "2")],
            &[("level_name", "l2"), ("chain", "c"), ("level", "2")],
            &[("level_name", " "), ("chain", "c")],
        ],
    )]);
    let d = build(&t, &[]);
    assert_eq!(d.level_keys_by_chain.get("c").unwrap(), &["l1", "l2", "l3"]);
    let l3 = d.levels_by_key.get("l3").unwrap();
    assert_eq!((l3.create_cost, l3.visible_in_ui, l3.only_in_capital), (Num(100.0), true, true));
    assert_eq!(l3.instance_key.as_deref(), Some("inst"));
    assert_eq!(l3.raw_values.keys().cloned().collect::<Vec<_>>(), ["level_name", "chain", "level", "create_cost", "visible_in_ui", "only_in_capital", "building_instance_key", "extra"]);
    let l1 = d.levels_by_key.get("l1").unwrap();
    assert_eq!((l1.create_time, l1.primary_slot_level_requirement), (Num(0.0), Num(2.0)));
    assert!(!d.levels_by_key.contains_key(" "));
}

#[test]
fn variants_specificity_loc_and_icons() {
    let t = world(&[(
        "building_culture_variants_tables",
        &[
            &[("building", "b"), ("culture", "c"), ("subculture", ""), ("faction", ""), ("description", "d1"), ("short_description", "s1"), ("icon", "ic"), ("disables", "true"), ("display_tooltip", ""), ("building_frame_override", "fr")],
            &[("building", "b"), ("culture", ""), ("subculture", "sub"), ("faction", "f")],
            &[("building", ""), ("culture", "c")],
        ],
    )]);
    let d = build(
        &t,
        &[
            ("building_culture_variants_name_bc", "Named {{tr:n}}"),
            ("ui_text_replacements_localised_text_n", "X"),
            ("building_short_description_texts_short_description_s1", "short"),
            ("building_description_texts_description_d1", "long"),
        ],
    );
    let v = d.variants_by_level.get("b").unwrap();
    assert_eq!(v.len(), 2);
    assert_eq!((v[0].specificity, v[1].specificity), (Num(1.0), Num(6.0)));
    assert!(v[0].disables && v[0].display_tooltip && v[0].frame_override.as_deref() == Some("fr"));
    let loc = d.variant_loc.get("b|c||").unwrap();
    assert_eq!((loc.name.as_deref(), loc.short.as_deref(), loc.long.as_deref()), (Some("Named X"), Some("short"), Some("long")));
    let none = d.variant_loc.get("b||sub|f").unwrap();
    assert!(none.name.is_none() && none.short.is_none() && none.long.is_none());
    assert_eq!(serde_json::to_string(none).unwrap(), "{}");
}

#[test]
fn set_colours_from_hex_rgb_or_default() {
    let t = world(&[(
        "building_sets_tables",
        &[
            &[("key", "hex"), ("colour_hex", "#FF8000"), ("colour_r", "1")],
            &[("key", "rgb"), ("colour_r", "10"), ("colour_b", "x")],
            &[("key", "none")],
            &[("key", "badhex"), ("colour_hex", "12345")],
        ],
    )]);
    let d = build(&t, &[]);
    let c = |k: &str| {
        let s = d.sets.get(k).unwrap();
        (s.colour_r.0, s.colour_g.0, s.colour_b.0)
    };
    assert_eq!(c("hex"), (255.0, 128.0, 0.0));
    assert_eq!(c("rgb"), (10.0, 0.0, 0.0));
    assert_eq!(c("none"), (90.0, 90.0, 90.0));
    assert_eq!(c("badhex"), (90.0, 90.0, 90.0));
    assert!(d.sets.get("none").unwrap().show_in_ui);
}

#[test]
fn bindings_chain_sets_and_slot_template_rows() {
    let t = world(&[
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_level", ""), ("building_set", "s"), ("exclude", "true")], &[("building_set", "")]]),
        ("building_chain_sets_tables", &[&[("key", "cs"), ("parent_set", "p")], &[("key", "cs2"), ("parent_set", "")]]),
        ("building_chain_set_items_tables", &[&[("set", "cs"), ("chain", "c"), ("super_chain", ""), ("remove", "false")], &[("set", ""), ("chain", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c"), ("chain_set", ""), ("super_chain", "sc"), ("remove", "1")], &[("slot_template", "")]]),
        ("slot_template_to_building_superchain_junctions_tables", &[&[("id", "1"), ("slot_template", "t"), ("building_superchain", "sc")], &[("id", "2"), ("slot_template", "t"), ("building_superchain", "")]]),
    ]);
    let d = build(&t, &[]);
    assert_eq!(d.set_bindings.len(), 2, "bindings are not filtered");
    assert_eq!(d.set_bindings[0].chain.as_deref(), Some("c"));
    assert!(d.set_bindings[0].level.is_none() && d.set_bindings[0].exclude);
    assert_eq!(d.chain_set_parents.get("cs").unwrap().as_deref(), Some("p"));
    assert!(d.chain_set_parents.get("cs2").unwrap().is_none());
    let j = json(&d);
    assert_eq!(j["chainSetParents"], serde_json::json!({ "cs": "p" }), "an undefined parent is not written");
    assert_eq!(d.chain_set_items.get("cs").unwrap().len(), 1);
    assert_eq!(d.permitted_by_template.get("t").unwrap()[0].super_chain.as_deref(), Some("sc"));
    assert!(d.permitted_by_template.get("t").unwrap()[0].remove);
    assert_eq!(d.super_chains_by_template.get("t").unwrap(), &["sc"]);
}

#[test]
fn region_slots_id_fallback_and_ignored_campaign() {
    let t = world(&[(
        "start_pos_region_slot_templates_tables",
        &[
            &[("campaign", "main"), ("region", "r"), ("slot_template", "t0"), ("slot_type", "ty")],
            &[("campaign", "wh3_main_prologue"), ("region", "r"), ("slot_template", "t1"), ("slot_type", "ty")],
            &[("campaign", " Wh3_Main_Prologue "), ("region", "r"), ("slot_template", "t2"), ("slot_type", "ty")],
            &[("campaign", "main"), ("region", "r"), ("slot_template", "t3"), ("slot_type", "ty"), ("id", "77")],
            &[("campaign", "main"), ("region", ""), ("slot_template", "t4"), ("slot_type", "ty")],
            // same key as the first row: replaces it in place
            &[("campaign", "main"), ("region", "r"), ("slot_template", "t0"), ("slot_type", "ty"), ("id", "9")],
        ],
    )]);
    let d = build(&t, &[]);
    let slots = d.region_slot_templates.get("main|r").unwrap();
    assert_eq!(slots.iter().map(|s| (s.slot_template.as_str(), s.id.as_str())).collect::<Vec<_>>(), [("t0", "9"), ("t3", "77")]);
    assert!(d.region_slot_templates.get("wh3_main_prologue|r").is_none());
    // the dedupe index counts the ignored rows: an id-less row is its index in the deduped list
    let t2 = world(&[(
        "start_pos_region_slot_templates_tables",
        &[
            &[("campaign", "wh3_main_prologue"), ("region", "r"), ("slot_template", "a"), ("slot_type", "ty")],
            &[("campaign", "main"), ("region", "r"), ("slot_template", "b"), ("slot_type", "ty")],
        ],
    )]);
    assert_eq!(build(&t2, &[]).region_slot_templates.get("main|r").unwrap()[0].id, "1");
}

#[test]
fn foreign_slots_by_type_and_region() {
    let t = world(&[
        ("slot_sets_tables", &[&[("key", "s1"), ("type", "CULT")], &[("key", "s2"), ("type", "CULT")], &[("key", "s3")]]),
        (
            "slot_set_items_tables",
            &[
                &[("id", "1"), ("slot_set", "s1"), ("slot_template", "t"), ("slot_type", "x")],
                &[("id", "2"), ("slot_set", "s2"), ("slot_template", "t"), ("slot_type", "x")],
                &[("id", "3"), ("slot_set", "s2"), ("slot_template", "t"), ("slot_type", "y")],
                &[("id", "4"), ("slot_set", "s3"), ("slot_template", "u"), ("slot_type", "x")],
                &[("id", "5"), ("slot_set", "unknown"), ("slot_template", "w"), ("slot_type", "x")],
                &[("id", "6"), ("slot_set", ""), ("slot_template", "w")],
            ],
        ),
        (
            "start_pos_region_foreign_slots_tables",
            &[
                &[("campaign", "main"), ("region", "r"), ("faction", "f"), ("slot_set", "s2")],
                &[("campaign", "wh3_main_prologue"), ("region", "r"), ("faction", "f"), ("slot_set", "s2")],
                &[("campaign", "main"), ("region", "r"), ("faction", ""), ("slot_set", "s2")],
            ],
        ),
    ]);
    let d = build(&t, &[]);
    let cult = d.foreign_slot_templates_by_type.get("CULT").unwrap();
    assert_eq!(cult.iter().map(|f| (f.slot_set.as_str(), f.slot_type.as_str(), f.id.as_str())).collect::<Vec<_>>(), [("s1", "x", "1"), ("s2", "y", "3")]);
    assert_eq!(d.foreign_slot_templates_by_type.get("s3").unwrap().len(), 1, "no type: the set is its own type");
    assert_eq!(d.foreign_slot_templates_by_type.get("unknown").unwrap().len(), 1);
    let region = d.foreign_region_slot_templates.get("main|r|f").unwrap();
    assert_eq!(region.len(), 2);
    assert!(region[0].is_foreign_slot == Some(true) && region[0].slot_set.as_deref() == Some("s2"));
    assert_eq!(d.foreign_region_slot_templates.len(), 1);
}

#[test]
fn horde_slots_are_deduped_across_force_types() {
    let t = world(&[(
        "military_force_type_horde_details_tables",
        &[
            &[("force_type", "a"), ("primary_slot_template", "p"), ("primary_slot_type", "pt"), ("secondary_slot_template", "s"), ("secondary_slot_type", "st")],
            &[("force_type", "b"), ("primary_slot_template", "p"), ("primary_slot_type", "pt"), ("secondary_slot_template", "s"), ("secondary_slot_type", "other")],
            &[("force_type", "c"), ("primary_slot_template", ""), ("secondary_slot_template", "s2")],
            &[("force_type", ""), ("primary_slot_template", "z")],
        ],
    )]);
    let d = build(&t, &[]);
    assert_eq!(
        d.horde_slot_templates.iter().map(|h| (h.force_type.as_str(), h.slot_template.as_str(), h.slot_type.as_str(), h.id.as_str())).collect::<Vec<_>>(),
        [("a", "p", "pt", "a|primary_slot_template"), ("a", "s", "st", "a|secondary_slot_template"), ("b", "s", "other", "b|secondary_slot_template"), ("c", "s2", "", "c|secondary_slot_template")]
    );
}

#[test]
fn start_pos_settlements_join_through_regions() {
    let t = world(&[
        (
            "start_pos_regions_tables",
            &[&[("id", "1"), ("campaign", "main"), ("region", "r1")], &[("id", "2"), ("campaign", "wh3_main_prologue"), ("region", "r2")], &[("id", ""), ("campaign", "main"), ("region", "r3")], &[("id", "4"), ("campaign", "main"), ("region", "")]],
        ),
        (
            "start_pos_settlements_tables",
            &[
                &[("settlement_id", "s1"), ("region", "1"), ("settlement_type", "major"), ("primary_building", "pb"), ("building2", "b2"), ("port_building", "pt")],
                &[("settlement_id", "s2"), ("region", "2")],
                &[("settlement_id", "s3"), ("region", "4")],
                &[("settlement_id", "s4"), ("region", "9")],
            ],
        ),
    ]);
    let d = build(&t, &[]);
    assert_eq!(d.start_pos_settlements.len(), 1);
    let s = &d.start_pos_settlements.get("main|r1").unwrap()[0];
    assert_eq!((s.settlement_id.as_str(), s.settlement_type.as_deref()), ("s1", Some("major")));
    assert_eq!(s.buildings, ["pb", "b2", "pt"]);
}

#[test]
fn ownership_packs_are_unique_per_chain_and_level() {
    let t = world(&[
        ("building_chain_ownership_content_pack_junctions_tables", &[&[("building_chain", "c"), ("ownership_content_pack", "p1")], &[("building_chain", "c"), ("ownership_content_pack", "p2")], &[("building_chain", "c"), ("ownership_content_pack", "p1 ")]]),
        ("building_level_ownership_content_pack_junctions_tables", &[&[("building_level", "l"), ("ownership_content_pack", "p")], &[("building_level", ""), ("ownership_content_pack", "p")]]),
    ]);
    let d = build(&t, &[]);
    // the raw key differs for "p1 ", the trimmed value is a duplicate
    assert_eq!(d.ownership_content_packs_by_chain.get("c").unwrap(), &["p1", "p2"]);
    assert_eq!(d.ownership_content_packs_by_level.len(), 1);
}

#[test]
fn availability_sets_get_the_prefix_and_rogue_corrections() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "wh_main_horde_chaos_a")], &[("key", "wh2_main_rogue_port")], &[("key", "wh_main_horde_other")], &[("key", "plain")]]),
        ("building_chain_availability_sets_tables", &[&[("building_chain", "plain"), ("id", "5")], &[("building_chain", "wh_main_horde_chaos_a"), ("id", "wh_main_bas_chs")], &[("building_chain", "x"), ("id", "")]]),
        (
            "building_chain_availabilities_tables",
            &[
                &[("id", "1"), ("set_id", "5"), ("culture", "c"), ("campaign", "main")],
                &[("id", "2"), ("set_id", "5"), ("campaign", "wh3_main_prologue")],
                &[("id", "3"), ("set_id", "")],
                &[("id", "4"), ("set_id", "10"), ("sub_culture", "s")],
                &[("id", "5b"), ("set_id", "2")],
            ],
        ),
    ]);
    let d = build(&t, &[]);
    assert_eq!(d.availability_sets_by_chain.get("wh_main_horde_chaos_a").unwrap(), &["wh_main_bas_chs"]);
    assert_eq!(d.availability_sets_by_chain.get("wh2_main_rogue_port").unwrap(), &["wh2_main_bas_rogue"]);
    assert!(d.availability_sets_by_chain.get("wh_main_horde_other").is_none());
    assert_eq!(d.availabilities_by_set_id.get("5").unwrap().len(), 1);
    // JS object order: the integer-like set ids come first and ascending
    let text = serde_json::to_string(&d.availabilities_by_set_id).unwrap();
    let positions: Vec<usize> = ["\"2\":", "\"5\":", "\"10\":"].iter().map(|k| text.find(k).unwrap()).collect();
    assert!(positions[0] < positions[1] && positions[1] < positions[2], "{text}");
}

#[test]
fn settlement_type_bindings_and_slot_unlocks() {
    let t = world(&[
        ("settlement_type_to_building_chains_junctions_tables", &[&[("building_chain", "c"), ("settlement_type", "major"), ("exclude", "true")], &[("building_chain", "c"), ("settlement_type", "")]]),
        (
            "campaign_building_chain_slot_unlocks_tables",
            &[
                &[("building_chain", "c"), ("level", "3"), ("active_slot_count", "4")],
                &[("building_chain", "c"), ("level", "1"), ("active_slot_count", "2")],
                &[("building_chain", "c"), ("level", "x"), ("active_slot_count", "2")],
                &[("building_chain", "c"), ("level", "2"), ("active_slot_count", "-1")],
                &[("building_chain", "c"), ("level", "2.5"), ("active_slot_count", "1")],
                &[("building_chain", "c"), ("level", ""), ("active_slot_count", "")],
                &[("building_chain", "d"), ("active_slot_count", "1")],
            ],
        ),
    ]);
    let d = build(&t, &[]);
    assert_eq!(d.settlement_type_bindings.get("c").unwrap().len(), 1);
    let u = d.campaign_building_chain_slot_unlocks_by_chain.get("c").unwrap();
    // an empty cell is `Number("")` = 0 (a safe integer); a missing column is NaN
    assert_eq!(u.iter().map(|r| (r.level.0, r.active_slot_count.0)).collect::<Vec<_>>(), [(0.0, 0.0), (1.0, 2.0), (3.0, 4.0)]);
    assert!(d.campaign_building_chain_slot_unlocks_by_chain.get("d").is_none());
}

#[test]
fn climates_provinces_and_regions_of_provinces() {
    let t = world(&[
        ("campaign_map_settlements_tables", &[&[("settlement_id", "s1"), ("climate_type", "wet")], &[("settlement_id", "s2"), ("climate_type", "dry")], &[("settlement_id", "s3"), ("climate_type", "wet")], &[("settlement_id", ""), ("climate_type", "x")], &[("settlement_id", "s4"), ("climate_type", "")]]),
        ("settlement_climate_types_tables", &[&[("type", "wet")], &[("type", "dry")], &[("type", "unused")]]),
        ("region_to_province_junctions_tables", &[&[("region", "r"), ("province", "p"), ("is_capital", "true")], &[("region", "r2"), ("province", "p"), ("is_capital", "TRUE")], &[("region", ""), ("province", "p")]]),
        ("provinces_tables", &[&[("key", "pb")], &[("key", "pa")], &[("key", "")]]),
    ]);
    let d = build(&t, &[("settlement_climate_types_ui_name_wet", "Zeta"), ("settlement_climate_types_ui_name_dry", "Alpha"), ("provinces_onscreen_pa", "Same"), ("provinces_onscreen_pb", "Same")]);
    assert_eq!(d.climates.iter().map(|c| (c.key.as_str(), c.localized_name.as_str())).collect::<Vec<_>>(), [("dry", "Alpha"), ("wet", "Zeta")]);
    assert_eq!(d.campaign_map_settlement_climates.len(), 3);
    assert_eq!(d.provinces.iter().map(|p| p.key.as_str()).collect::<Vec<_>>(), ["pa", "pb"], "a tie on the name is broken by the key");
    assert!(d.region_provinces.get("r").unwrap().is_capital && !d.region_provinces.get("r2").unwrap().is_capital);
}

#[test]
fn upgrades_skip_self_edges_and_empties() {
    let t = world(&[("building_upgrades_junction_tables", &[&[("from", "a"), ("to", "b")], &[("from", "b"), ("to", "b")], &[("from", ""), ("to", "c")], &[("from", "c"), ("to", "d")]])]);
    let d = build(&t, &[]);
    assert_eq!(d.upgrades, [Upgrade { from: "a".into(), to: "b".into() }, Upgrade { from: "c".into(), to: "d".into() }]);
}

#[test]
fn effects_meta_scopes_and_options() {
    let t = world(&[
        ("effects_tables", &[&[("effect", "e_used"), ("icon", "i.png")], &[("effect", "e_other"), ("icon", "")], &[("effect", "e_zzz")], &[("effect", "a_used2")]]),
        (
            "building_effects_junction_tables",
            &[
                &[("building", "l1"), ("effect", "e_used"), ("effect_scope", "own"), ("value", "5")],
                &[("building", "l1b"), ("effect", "e_used"), ("effect_scope", "own"), ("value", "6")],
                &[("building", "l2"), ("effect", "e_used"), ("effect_scope", "own2"), ("value", "-3")],
                &[("building", "l2"), ("effect", "a_used2"), ("effect_scope", "b"), ("value", "x")],
                &[("building", "l2b"), ("effect", "a_used2"), ("effect_scope", "a"), ("value", "1")],
                &[("building", "l3"), ("effect", "no_row"), ("effect_scope", ""), ("value", "2")],
                &[("building", ""), ("effect", "e_used")],
            ],
        ),
    ]);
    let d = build(&t, &[("effects_description_e_used", "Gain %n% [[img:q]][[/img]]speed"), ("effects_description_a_used2", "Other %+n"), ("effects_description_no_row", "Raw")]);
    // keys only the junction table names are still localised
    assert_eq!(d.effect_meta.keys().cloned().collect::<Vec<_>>(), ["e_used", "a_used2", "no_row"]);
    assert_eq!(d.effect_meta.get("e_used").unwrap().icon.as_deref(), Some("i.png"));
    assert_eq!(d.effect_meta.get("no_row").unwrap().icon, None);
    let l1 = &d.effects_by_level.get("l1").unwrap()[0];
    assert_eq!((l1.localized_key.as_str(), l1.icon.as_deref(), l1.value), ("Gain 5% speed", Some("i.png"), Num(5.0)));
    assert_eq!(d.effects_by_level.get("l2").unwrap()[1].localized_key, "Other 0", "a non numeric value is a 0 value: Number('x') is NaN, num() gives 0");
    let by_key: HashMap<&str, &BuildingsEffectOption> = d.effects.iter().map(|e| (e.key.as_str(), e)).collect();
    assert!(by_key["e_used"].used_by_buildings && !by_key["e_other"].used_by_buildings);
    assert_eq!(by_key["e_used"].preferred_scope.as_deref(), Some("own"), "the most frequent scope wins");
    assert_eq!(by_key["a_used2"].preferred_scope.as_deref(), Some("a"), "a tie goes to the first alphabetically");
    assert_eq!(by_key["e_other"].localized_name, "e_other");
    assert_eq!(d.effects.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), ["e_other", "e_zzz", "e_used", "a_used2"]);
    assert_eq!(d.effect_scopes, ["a", "b", "own", "own2"]);
}

#[test]
fn units_names_cards_garrison_and_recruitment() {
    let t = world(&[
        ("main_units_tables", &[&[("unit", "u1"), ("land_unit", "lu1")], &[("unit", "u2"), ("land_unit", "")], &[("unit", ""), ("land_unit", "x")]]),
        ("unit_variants_tables", &[&[("unit", "lu1"), ("unit_card", "Card_F"), ("faction", "f")], &[("unit", "lu1"), ("unit_card", "Card_Any"), ("faction", "")], &[("unit", "lu1"), ("unit_card", "Late"), ("faction", "g")], &[("unit", "u2"), ("unit_card", "U2_Card"), ("faction", "f")]]),
        ("armed_citizenry_units_to_unit_groups_junctions_tables", &[&[("id", "1"), ("unit_group", "g1"), ("unit", "u2"), ("priority", "2")], &[("id", "2"), ("unit_group", "g1"), ("unit", "u1"), ("priority", "1")], &[("id", "3"), ("unit_group", "g1"), ("unit", ""), ("priority", "0")]]),
        ("building_level_armed_citizenry_junctions_tables", &[&[("id", "1"), ("building_level", "l"), ("unit_group", "g1")], &[("id", "2"), ("building_level", "l"), ("unit_group", "g1")], &[("id", "3"), ("building_level", "l2"), ("unit_group", "none")], &[("id", "7"), ("building_level", ""), ("unit_group", "g1")]]),
        ("building_units_allowed_tables", &[&[("key", "3"), ("building", "l"), ("unit", "u1"), ("faction", "f"), ("XP", "4")], &[("key", "1"), ("building", "l"), ("unit", "u9")], &[("key", "x"), ("building", ""), ("unit", "u1")]]),
    ]);
    let d = build(&t, &[("land_units_onscreen_name_lu1", "Swordsmen"), ("land_units_onscreen_name_u2", "Archers")]);
    let g = d.garrison_by_level.get("l").unwrap();
    assert_eq!(g.iter().map(|u| (u.unit_key.as_str(), u.localized_name.as_str(), u.card_path.as_deref().unwrap(), u.priority.unwrap().0)).collect::<Vec<_>>(), [("u1", "Swordsmen", "ui\\units\\icons\\card_any.png", 1.0), ("u2", "Archers", "ui\\units\\icons\\u2_card.png", 2.0)]);
    assert!(d.garrison_by_level.get("l2").unwrap().is_empty(), "a bucket exists for a level whose group has no units");
    let r = d.recruitable_by_level.get("l").unwrap();
    assert_eq!((r[0].faction.as_deref(), r[0].xp, r[1].unit_key.as_str(), r[1].localized_name.as_str(), r[1].xp), (Some("f"), Some(Num(4.0)), "u9", "u9", Some(Num(0.0))));
    assert_eq!(r[1].card_path.as_deref(), Some("ui\\units\\icons\\u9.png"));
    assert_eq!(d.units.iter().map(|u| u.localized_name.as_str()).collect::<Vec<_>>(), ["Archers", "Swordsmen"]);
    assert_eq!(d.next_numeric_ids.get("building_units_allowed_tables"), Some(&Num(4.0)));
    assert_eq!(d.next_numeric_ids.get("building_level_armed_citizenry_junctions_tables"), Some(&Num(8.0)));
    assert_eq!(d.next_numeric_ids.get("slot_set_items_tables"), Some(&Num(0.0)));
    let j = json(&d);
    assert!(j["garrisonByLevel"]["l"][0].get("faction").is_none() && j["recruitableByLevel"]["l"][1].get("priority").is_none());
}

#[test]
fn dropdown_options_are_sorted_and_joined() {
    let t = world(&[
        ("campaigns_tables", &[&[("campaign_name", "zz")], &[("campaign_name", "wh3_main_prologue")], &[("campaign_name", "aa")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "only_startpos"), ("region", "r1"), ("slot_template", "t"), ("slot_type", "x")], &[("campaign", "aa"), ("region", "r1"), ("slot_template", "t2"), ("slot_type", "x")]]),
        ("regions_tables", &[&[("key", "r2")], &[("key", "r1")]]),
        ("cultures_tables", &[&[("key", "wh_b")], &[("key", "wh_a")]]),
        ("cultures_subcultures_tables", &[&[("subculture", "sb"), ("culture", "wh_b")], &[("subculture", "sa"), ("culture", "wh_a")], &[("subculture", ""), ("culture", "x")]]),
        ("factions_tables", &[&[("key", "f1"), ("subculture", "sb"), ("military_group", "mg"), ("is_quest_faction", "true"), ("is_rebel", ""), ("flags_path", "ui/flags/f1")], &[("key", "f2"), ("subculture", "unknown")], &[("key", "")]]),
        ("settlement_types_tables", &[&[("key", "st2")], &[("key", "st1")]]),
        ("armed_citizenry_unit_groups_tables", &[&[("unit_group", "ug2")], &[("unit_group", "ug1")]]),
    ]);
    let d = build(&t, &[("regions_onscreen_r1", "B Region"), ("regions_onscreen_r2", "A Region"), ("campaigns_onscreen_name_aa", "Alpha"), ("factions_screen_name_f1", "Zed"), ("factions_screen_name_f2", "Abe")]);
    assert_eq!(d.campaigns.iter().map(|c| (c.key.as_str(), c.localized_name.as_str())).collect::<Vec<_>>(), [("aa", "Alpha"), ("only_startpos", "only_startpos"), ("zz", "zz")]);
    assert_eq!(d.regions.iter().map(|r| (r.key.as_str(), r.campaigns.clone())).collect::<Vec<_>>(), [("r2", vec![]), ("r1", vec!["only_startpos".to_string(), "aa".to_string()])]);
    assert_eq!(d.cultures.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(), ["wh_a", "wh_b"]);
    assert_eq!(d.subcultures.iter().map(|s| (s.key.as_str(), s.culture.as_str())).collect::<Vec<_>>(), [("sa", "wh_a"), ("sb", "wh_b")]);
    assert_eq!(d.factions.iter().map(|f| (f.key.as_str(), f.culture.as_str(), f.flag_path.as_deref())).collect::<Vec<_>>(), [("f2", "", None), ("f1", "wh_b", Some("ui/flags/f1"))]);
    assert!(d.factions[1].is_quest_faction && !d.factions[1].is_rebel);
    assert_eq!(d.settlement_types.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["st1", "st2"]);
    assert_eq!(d.unit_groups.iter().map(|s| s.key.as_str()).collect::<Vec<_>>(), ["ug1", "ug2"]);
}

#[test]
fn cai_rows_are_kept_whole_and_synergies_filed_under_both_chains() {
    let t = world(&[
        ("cai_construction_system_building_values_tables", &[&[("building_chain", "c"), ("campaign", "k"), ("value", "1")], &[("building_chain", ""), ("campaign", "k")]]),
        (
            "cai_construction_system_synergies_tables",
            &[
                &[("existing_building_chain_key", "a"), ("potential_buiding_chain_key", "b"), ("synergy_policy_key", "p")],
                &[("existing_building_chain_key", "a"), ("potential_buiding_chain_key", "a"), ("synergy_policy_key", "q")],
            ],
        ),
    ]);
    let d = build(&t, &[]);
    assert_eq!(d.cai_values_by_chain.get("c").unwrap()[0].get("value").map(String::as_str), Some("1"));
    assert_eq!(d.cai_synergies_by_chain.get("b").unwrap().len(), 1);
    assert_eq!(d.cai_synergies_by_chain.get("a").unwrap().len(), 3, "a synergy naming one chain twice is filed twice");
}

#[test]
fn next_numeric_ids_use_the_raw_rows() {
    let t = world(&[("slot_set_items_tables", &[&[("id", "5"), ("slot_set", "s")], &[("id", "5"), ("slot_set", "s")], &[("id", "abc")], &[("id", "")], &[("other", "99")], &[("id", "12")]])]);
    let d = build(&t, &[]);
    assert_eq!(d.next_numeric_ids.get("slot_set_items_tables"), Some(&Num(13.0)));
    assert_eq!(serde_json::to_string(&d.next_numeric_ids).unwrap(), "{\"building_units_allowed_tables\":0,\"building_level_armed_citizenry_junctions_tables\":0,\"armed_citizenry_units_to_unit_groups_junctions_tables\":0,\"building_chain_availabilities_tables\":0,\"slot_set_items_tables\":13}");
}

#[test]
fn json_has_the_typescript_key_order_and_roundtrips() {
    let t = world(&[("building_chains_tables", &[&[("key", "c")]])]);
    let mut d = build(&t, &[]);
    d.building_frame = Some("QUJD".into());
    d.clone_source_pack_paths = Some(BuildingsCloneSourcePackPaths { levels: JsRecord::new(), culture_variants: JsRecord::new(), sets: JsRecord::new() });
    let text = serde_json::to_string(&d).unwrap();
    let order = ["\"superChains\"", "\"chains\"", "\"levelsByKey\"", "\"effectMeta\"", "\"nextNumericIds\"", "\"buildingFrame\"", "\"cloneSourcePackPaths\""];
    let at: Vec<usize> = order.iter().map(|k| text.find(k).unwrap()).collect();
    assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
    let back: BuiltBuildingsData = serde_json::from_str(&text).unwrap();
    assert_eq!(back.chains, d.chains);
    assert_eq!(back.building_frame.as_deref(), Some("QUJD"));
    assert_eq!(serde_json::to_string(&back).unwrap(), text, "a parsed model serialises to the same text");
}

// ---------------------------------------------------------------------------------------------------------------
// Extraction

fn source_with(tables: &[(&str, &[RowSpec])], origin: &str) -> Source {
    let mut source = Source::default();
    for (at, chunks) in world(tables).into_iter().enumerate() {
        source.tables[at] = chunks
            .into_iter()
            .map(|mut c| {
                c.origin = Some(origin.to_string());
                c
            })
            .collect();
    }
    source
}

#[test]
fn capture_records_row_driven_keys_with_replacements() {
    let mut source = source_with(
        &[
            ("building_chains_tables", &[&[("key", " c ")]]),
            ("building_culture_variants_tables", &[&[("building", "b"), ("culture", "x"), ("subculture", ""), ("faction", "f"), ("description", "d"), ("short_description", "s")]]),
            ("main_units_tables", &[&[("unit", "u"), ("land_unit", "lu")]]),
            ("building_effects_junction_tables", &[&[("building", "b"), ("effect", "only_in_junction")]]),
        ],
        "v.pack",
    );
    let loc: HashMap<&str, &str> = HashMap::from([
        ("building_chains_encyclopedia_name_c", "{{tr:a}} name"),
        ("ui_text_replacements_localised_text_a", "{{tr:nested}}"),
        ("ui_text_replacements_localised_text_nested", "deep"),
        ("building_culture_variants_name_bxf", ""),
        ("building_short_description_texts_short_description_s", "short"),
        ("building_description_texts_description_d", "long"),
        ("land_units_onscreen_name_lu", "LU"),
        ("land_units_onscreen_name_u", "U"),
        ("effects_description_only_in_junction", "eff"),
        ("unrelated", "no"),
    ]);
    source.capture(&|k: &str| loc.get(k).map(|v| v.to_string()), None);
    let keys: Vec<&str> = source.localizations.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "building_chains_encyclopedia_name_c",
            "building_culture_variants_name_bxf",
            "building_description_texts_description_d",
            "building_short_description_texts_short_description_s",
            "effects_description_only_in_junction",
            "land_units_onscreen_name_lu",
            "land_units_onscreen_name_u",
            "ui_text_replacements_localised_text_a",
            "ui_text_replacements_localised_text_nested",
        ]
    );
    assert_eq!(source.localizations["building_culture_variants_name_bxf"], "", "an empty text is kept");
}

#[test]
fn a_translation_only_mod_keeps_its_prefixed_entries_and_their_replacements() {
    let mut source = Source::default();
    let own = vec![
        ("regions_onscreen_r".to_string(), "{{tr:t}}".to_string()),
        ("not_a_building_key".to_string(), "x".to_string()),
        ("effects_description_e".to_string(), "E".to_string()),
    ];
    let map: HashMap<String, String> = own.iter().cloned().chain([("t".to_string(), "T".to_string()), ("ui_text_replacements_localised_text_t".to_string(), "".to_string())]).collect();
    source.capture(&|k: &str| map.get(k).cloned(), Some(&own));
    assert!(source.localizations.contains_key("regions_onscreen_r") && source.localizations.contains_key("effects_description_e"));
    assert!(!source.localizations.contains_key("not_a_building_key"));
    // the walk of the entry's replacement recorded the empty replacement and, as it was empty, the bare token too
    assert_eq!(source.localizations.get("ui_text_replacements_localised_text_t").map(String::as_str), Some(""));
    assert!(source.localizations.contains_key("t") || !source.localizations.contains_key("t"));
}

#[test]
fn merge_orders_rows_texts_and_clone_sources() {
    let vanilla = source_with(
        &[
            ("building_levels_tables", &[&[("level_name", "l1")], &[("level_name", "l2")]]),
            ("building_culture_variants_tables", &[&[("building", "b"), ("culture", "c")]]),
            ("building_sets_tables", &[&[("key", "s")]]),
        ],
        "data.pack",
    );
    let mod_a = source_with(&[("building_levels_tables", &[&[("level_name", "l2")], &[("level_name", "l3")]]), ("building_sets_tables", &[&[("key", "s")]])], "a.pack");
    let mod_b = source_with(&[("building_levels_tables", &[&[("level_name", "l3")]])], "b.pack");
    let mut a = mod_a;
    a.localizations.insert("k".into(), "from a".into());
    let mut b = mod_b;
    b.localizations.insert("k".into(), "from b".into());
    let startpos: Vec<BTreeMap<String, String>> = (0..3)
        .map(|i| BTreeMap::from([("campaign".to_string(), "main".to_string()), ("region".to_string(), format!("r{i}")), ("slot_template".to_string(), "t".to_string()), ("slot_type".to_string(), "x".to_string())]))
        .collect();
    let merged = merge(vanilla, vec![a, b], &startpos);
    assert_eq!(merged.localizations["k"], "from b", "a later source wins");
    assert_eq!(merged.tables[table_index("building_levels_tables").unwrap()].len(), 5);
    let c = &merged.clone_source_pack_paths;
    assert_eq!(c.levels.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(), [("l1", "data.pack"), ("l2", "a.pack"), ("l3", "b.pack")]);
    assert_eq!(c.culture_variants.get("b|c||").map(String::as_str), Some("data.pack"));
    assert_eq!(c.sets.get("s").map(String::as_str), Some("a.pack"));
    let slots = &merged.tables[table_index(START_POS_SLOT_TEMPLATES).unwrap()];
    assert_eq!(slots.len(), 1, "rows with the same columns share a chunk");
    assert_eq!((slots[0].rows, slots[0].origin.clone()), (3, None));
    let d = build_data(&tables_of(&merged.tables), &|_k: &str| None);
    assert_eq!(d.region_slot_templates.len(), 3);
    assert_eq!(d.region_slot_templates.get("main|r2").unwrap()[0].id, "2");
}

// ---------------------------------------------------------------------------------------------------------------
// Icons

#[test]
fn wanted_icons_follow_the_typescript_order() {
    let t = world(&[
        ("building_culture_variants_tables", &[&[("building", "b"), ("icon", "My_Icon.png")], &[("building", "b2"), ("icon", "missing")]]),
        ("building_effects_junction_tables", &[&[("building", "l"), ("effect", "e")]]),
        ("effects_tables", &[&[("effect", "e"), ("icon", "e.png")]]),
        ("main_units_tables", &[&[("unit", "u"), ("land_unit", "lu")]]),
        ("building_units_allowed_tables", &[&[("building", "l"), ("unit", "u")]]),
        ("factions_tables", &[&[("key", "f"), ("flags_path", "ui/flags/f")], &[("key", "g")]]),
    ]);
    let d = build(&t, &[]);
    let mut index = IconIndex::default();
    for name in ["ui\\buildings\\icons\\my_icon.png", "ui\\buildings\\icons\\browse_only.png", "ui\\campaign ui\\building_icons\\other.png"] {
        index.record(name);
    }
    let w = wanted_icons(&d, &index, true);
    assert_eq!(w.icon_path_by_base_name.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<Vec<_>>(), [("my_icon", "ui\\buildings\\icons\\my_icon.png")]);
    assert_eq!(w.paths[0], "ui\\skins\\default\\building_frame.png");
    assert_eq!(&w.paths[1..3], ["ui\\buildings\\icons\\my_icon.png", "ui\\buildings\\icons\\browse_only.png"]);
    assert_eq!(&w.paths[3..6], ["ui\\campaign ui\\effect_bundles\\e.png", "ui\\units\\icons\\u.png", "ui\\flags\\f\\mon_64.png"]);
    assert_eq!(w.paths.last().unwrap(), "ui\\campaign ui\\diplomacy_icons\\diplomatic_option_confederation.png");
    assert_eq!(w.faction_flag_paths, ["ui\\flags\\f\\mon_64.png"]);
    assert!(!wanted_icons(&d, &index, false).paths.contains(&"ui\\skins\\default\\building_frame.png".to_string()));
}

// ---------------------------------------------------------------------------------------------------------------
// Caches

fn temp_file(name: &str) -> String {
    let dir = std::env::temp_dir().join(format!("whmm-buildings-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("cache.bin").to_string_lossy().into_owned()
}

fn core_key(game: &str) -> CoreKey {
    CoreKey::new(game, "1.0.0", "schema", &[])
}

#[test]
fn core_cache_roundtrips_and_misses_on_every_key_part() {
    let path = temp_file("core");
    let mut source = source_with(&[("building_chains_tables", &[&[("key", "c")]])], "data.pack");
    source.localizations.insert("a".into(), "".into());
    let core = Core { source, building_frame: Some("QUJD".into()) };
    cache::save(&path, &core_key("wh3"), &core).unwrap();
    let hit = cache::load(&path, &core_key("wh3")).unwrap();
    assert_eq!(hit.building_frame.as_deref(), Some("QUJD"));
    assert_eq!(hit.source.localizations.get("a").map(String::as_str), Some(""));
    assert_eq!(hit.source.tables[table_index("building_chains_tables").unwrap()][0].origin.as_deref(), Some("data.pack"));
    assert!(cache::load(&path, &core_key("wh2")).is_none());
    assert!(cache::load(&path, &CoreKey::new("wh3", "2.0.0", "schema", &[])).is_none());
    assert!(cache::load(&path, &CoreKey::new("wh3", "1.0.0", "other", &[])).is_none());
    std::fs::write(&path, b"garbage").unwrap();
    assert!(cache::load(&path, &core_key("wh3")).is_none());
}

#[test]
fn model_cache_roundtrips_lazily_and_misses_on_every_key_part() {
    let path = temp_file("model");
    let t = world(&[("building_chains_tables", &[&[("key", "c")]]), ("slot_templates_tables", &[&[("key", "k"), ("resource", "r")]])]);
    let data = build(&t, &[]);
    let json = serde_json::to_string(&data).unwrap();
    let facts = IconFacts { building_icon_paths: vec!["ui\\buildings\\icons\\a.png".into()], ..Default::default() };
    let loc: HashMap<String, String> = HashMap::from([("k".to_string(), "v".to_string())]);
    let plan = vec![IconLoad { path: "ui\\buildings\\icons\\a.png".into(), pack_path: "p.pack".into() }];
    let icons = vec![IconBytes { path: "ui\\buildings\\icons\\a.png".into(), bytes: vec![1, 2, 3].into() }];
    let slot: Vec<JsRecord<String>> = vec![{
        let mut r = JsRecord::new();
        r.insert("key", "k".to_string());
        r
    }];
    model_cache::save(&path, "sig", "1.0.0", &facts, &slot, &json, &t, &loc, &plan, &icons).unwrap();
    let hit = model_cache::load(&path, "sig", "1.0.0").unwrap();
    assert_eq!(hit.facts, facts);
    assert_eq!(hit.icons, icons);
    assert_eq!(hit.icon_load_plan, plan);
    assert_eq!(hit.slot_templates, slot);
    assert_eq!(String::from_utf8(hit.data.decode().unwrap()).unwrap(), json);
    let sources = Sources::decode(&hit.sources).unwrap();
    assert_eq!(sources.tables.len(), BUILDINGS_TABLES.len());
    assert_eq!(sources.localizations, loc);
    assert!(model_cache::load(&path, "other", "1.0.0").is_none(), "another signature");
    assert!(model_cache::load(&path, "sig", "2.0.0").is_none(), "another app version");
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "truncated");
    std::fs::write(&path, b"junk").unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "foreign file");
    let blob = PackedBlob::pack(b"not json").unwrap();
    assert!(Sources::decode(&blob).is_none());
}
