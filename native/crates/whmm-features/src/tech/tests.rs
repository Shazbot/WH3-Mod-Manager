use super::assemble::{self, Ctx};
use super::extract::{RawTech, Tech, TECH_TABLES};
use super::query;
use crate::input::{PackTables, TableRows};
use std::collections::HashMap;

fn table(pack: &mut PackTables, name: &'static str, columns: &[&str], rows: &[&[&str]]) {
    let spec = TECH_TABLES.iter().find(|s| s.name == name).expect("table");
    let columns = columns
        .iter()
        .enumerate()
        .map(|(c, n)| ((*n).to_string(), rows.iter().map(|r| r[c].to_string()).collect()))
        .collect();
    pack.tables.entry(spec.name).or_default().push(TableRows { file_name: format!("db\\{name}\\data__"), row_count: rows.len(), columns });
}

const NODE_COLS: &[&str] = &["key", "technology_key", "technology_node_set", "tier", "indent", "required_parents", "pixel_offset_x", "research_points_required", "optional_ui_group"];
const TECH_COLS: &[&str] = &["key", "icon_name", "is_hidden", "building_level", "research_points_required", "unique_index"];
const JUNC_COLS: &[&str] = &["technology", "effect", "effect_scope", "value"];

fn vanilla() -> PackTables {
    let mut p = PackTables::default();
    table(&mut p, "technology_node_sets_tables", &["key", "campaign_key", "localised_name"], &[&["set_b", "main", "Beta"], &["set_a", "main", ""]]);
    table(
        &mut p,
        "technology_nodes_tables",
        NODE_COLS,
        &[
            &["n1", "t1", "set_a", "1", "0", "0", "0", "100", ""],
            &["n2", "t2", "set_a", "2", "1", "1", "5", "x", "grp"],
            &["n3", "t3", "set_b", "1", "0", "0", "0", "10", ""],
            &["", "t3", "set_b", "1", "0", "0", "0", "10", ""],
        ],
    );
    table(
        &mut p,
        "technology_node_links_tables",
        &["parent_key", "child_key", "parent_link_position", "child_link_position_offset", "visible_in_ui"],
        &[&["n1", "n2", "3", "0.500", "0"], &["n1", "n3", "", "", ""]],
    );
    table(&mut p, "technology_ui_tabs_tables", &["key", "sort_order", "tier_offset"], &[&["tab_b", "2", "0"], &["tab_a", "1", "1"]]);
    table(
        &mut p,
        "technology_ui_tabs_to_technology_nodes_junctions_tables",
        &["tab", "node"],
        &[&["tab_a", "n1"], &["tab_a", "n1"], &["tab_a", "n3"], &["tab_b", "n2"]],
    );
    table(&mut p, "technology_ui_groups_tables", &["key", "colour_red", "colour_green", "colour_blue", "colour_hex"], &[&["grp", "255", "0", "10", ""]]);
    table(
        &mut p,
        "technology_ui_groups_to_technology_nodes_junctions_tables",
        &["tech_ui_group", "top_left_node", "bottom_right_node"],
        &[&["grp", "n1", "n2"], &["other", "n3", "n9"]],
    );
    table(
        &mut p,
        "technologies_tables",
        TECH_COLS,
        &[
            &["t1", "Icon_One.PNG", "false", "wh_main_chs_port_ruin", "100", "7"],
            &["t2", "icon_two", "1", "bld", "x", "8"],
            &["t3", "", "", "", "10", ""],
        ],
    );
    table(&mut p, "effects_tables", &["effect", "icon"], &[&["e1", "e1.png"], &["e2", ""], &["e3", "e3.png"]]);
    table(
        &mut p,
        "technology_effects_junction_tables",
        JUNC_COLS,
        &[&["t1", "e1", "", "5"], &["t1", "e2", "faction_to_faction_own", ""], &["t2", "e1", "scope_two", "-3"]],
    );
    p
}

fn mod_a() -> PackTables {
    let mut p = PackTables::default();
    table(&mut p, "technology_node_sets_tables", &["key", "campaign_key", "localised_name"], &[&["set_a", "mod", "Alpha"]]);
    table(&mut p, "technology_nodes_tables", NODE_COLS, &[&["n1", "t1", "set_a", "4", "0", "0", "0", "100", ""], &["n4", "t4", "set_a", "1", "0", "0", "0", "1", ""]]);
    table(&mut p, "technologies_tables", TECH_COLS, &[&["t1", "icon_one", "true", "", "150", "7"], &["t4", "icon_four", "false", "", "5", "9"]]);
    table(&mut p, "technology_effects_junction_tables", JUNC_COLS, &[&["t1", "e1", "other_scope", "9"]]);
    p
}

fn folded() -> Tech {
    let mut raw = RawTech::default();
    raw.apply_pack(&vanilla());
    raw.apply_pack(&mod_a());
    Tech::new(raw)
}

fn locs() -> HashMap<String, String> {
    [
        ("effects_description_e1", "Gain %+n% speed"),
        ("effects_description_e2", "Plain effect"),
        ("technologies_onscreen_name_t1", "First {{tr:other_loc}}"),
        ("other_loc", "tech"),
        ("technologies_onscreen_name_t2", "Zeta"),
        ("technologies_onscreen_name_t4", "Alpha tech"),
        ("technologies_short_description_t1", "short"),
        ("technology_ui_tabs_localised_name_tab_a", "Tab A"),
        ("technology_ui_tabs_tooltip_string_tab_a", "tip"),
        ("technology_ui_groups_optional_display_name_grp", "Group"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect()
}

fn with_ctx<R>(f: impl FnOnce(&Ctx<'_>) -> R) -> R {
    let map = locs();
    let get = move |k: &str| map.get(k).cloned();
    let exists = |p: &str| p.to_lowercase().ends_with("icon_one.png") || p.ends_with("e1.png");
    f(&Ctx { get: &get, icon_exists: &exists, generation: 3 })
}

#[test]
fn later_rows_replace_in_place_and_keep_records() {
    let tech = folded();
    // set_b stays first, set_a was replaced by the mod's row (first position, last value)
    let keys: Vec<&str> = tech.sets.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, ["set_b", "set_a"]);
    let set_a = &tech.sets[1];
    assert_eq!((set_a.campaign_key.as_deref(), set_a.localized_name.as_deref(), set_a.node_count), (Some("mod"), Some("Alpha"), 3));
    // the invalid node (no key) is skipped, n1 was overwritten in place
    let nodes: Vec<(&str, f64)> = tech.nodes.iter().map(|n| (n.node_key.as_str(), n.tier)).collect();
    assert_eq!(nodes, [("n1", 4.0), ("n2", 2.0), ("n3", 1.0), ("n4", 1.0)]);
    assert_eq!(tech.nodes[1].research_points_required, 0.0, "unparsable number is the fallback");
    // records keep every field in schema order
    let rec = tech.raw.technologies.get("t1").unwrap();
    assert_eq!(rec.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), TECH_COLS);
    assert_eq!(rec[2].1, "true");
    // building level normalised (the port ruin ones were replaced by the mod's empty one here, t2 keeps its own)
    assert_eq!(tech.technology("t1").unwrap().building_level, None);
    assert_eq!(tech.technology("t2").unwrap().building_level.as_deref(), Some("bld"));
    assert!(tech.technology("t2").unwrap().is_hidden);
    // junction rows: the mod replaced (t1, e1); the scope of an effect is the first non-empty one ever seen
    let rec = tech.raw.tech_effects.get("t1").unwrap().get("e1").unwrap();
    assert_eq!(rec[3].1, "9");
    assert_eq!(tech.raw.effect_scopes.get("e1").map(String::as_str), Some("scope_two"));
    assert_eq!(tech.raw.effect_scopes.get("e2").map(String::as_str), Some("faction_to_faction_own"));
    // links keep the parent|child key and the parse defaults
    let first = &tech.links[0];
    assert_eq!((first.parent_link_position, first.child_link_position_offset, first.visible_in_ui), (3.0, 0.5, false));
    let second = &tech.links[1];
    assert_eq!((second.parent_link_position, second.child_link_position, second.visible_in_ui), (2.0, 4.0, true));
    // ui groups: colour hex from the components
    assert_eq!(tech.raw.ui_groups.get("grp").unwrap().colour_hex, "FF000A");
    assert_eq!(tech.raw.ui_tab_to_nodes.get("tab_a").unwrap(), &["n1".to_string(), "n3".to_string()]);
}

#[test]
fn the_node_sets_sort_by_name_or_key() {
    let tech = folded();
    // "Alpha" (set_a), "Beta" (set_b)
    let sets = assemble::node_sets(&tech);
    let names: Vec<&str> = sets.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(names, ["set_a", "set_b"]);
}

#[test]
fn a_tree_has_locs_effects_links_tabs_and_groups() {
    let tech = folded();
    with_ctx(|ctx| {
        assert!(assemble::build_tree(&tech, ctx, "missing").is_none());
        let tree = assemble::build_tree(&tech, ctx, "set_a").unwrap();
        let json = serde_json::to_value(&tree).unwrap();
        let n1 = &json["nodes"][0];
        assert_eq!(n1["nodeKey"], "n1");
        assert_eq!(n1["localizedName"], "First tech", "{{{{tr:}}}} resolved");
        assert_eq!(n1["shortDescription"], "short");
        assert!(n1.get("longDescription").is_none());
        assert_eq!(n1["iconPath"], "ui\\campaign ui\\technologies\\icon_one.png");
        assert_eq!(n1["iconData"], "whmm://icon/3/ui%5Ccampaign%20ui%5Ctechnologies%5Cicon_one.png");
        assert_eq!(n1["isHidden"], true);
        assert!(n1.get("buildingLevel").is_none());
        // effect text with the value, and an effect without text keeps its key
        assert_eq!(n1["effects"][0]["effectKey"], "e1");
        assert_eq!(n1["effects"][0]["localizedKey"], "Gain +9% speed", "{n1}");
        assert_eq!(n1["effects"][0]["icon"], "e1.png");
        assert_eq!(n1["effects"][0]["iconData"], "whmm://icon/3/ui%5Ccampaign%20ui%5Ceffect_bundles%5Ce1.png");
        assert_eq!(n1["effects"][1]["localizedKey"], "Plain effect");
        assert!(n1["effects"][1].get("value").is_none() && n1["effects"][1].get("icon").is_none());
        // a node without a loc falls back to the technology key
        assert_eq!(json["nodes"][2]["localizedName"], "Alpha tech");
        // key order of a node, as the TypeScript object
        let text = serde_json::to_string(&tree.nodes[0]).unwrap();
        assert!(text.starts_with("{\"nodeKey\":\"n1\",\"technologyKey\":\"t1\",\"setKey\":\"set_a\",\"tier\":4,\"indent\":0,"), "{text}");
        assert!(text.contains("\"localizedName\":\"First tech\",\"shortDescription\""), "{text}");
        // links within the set only
        assert_eq!(json["links"].as_array().unwrap().len(), 1);
        assert_eq!(json["links"][0]["childKey"], "n2");
        // tabs: sorted by sortOrder, only those with nodes in the set, loc fallbacks
        assert_eq!(json["uiTabs"][0]["key"], "tab_a");
        assert_eq!(json["uiTabs"][0]["localizedName"], "Tab A");
        assert_eq!(json["uiTabs"][0]["tooltipString"], "tip");
        assert_eq!(json["uiTabs"][1]["localizedName"], "tab_b");
        assert_eq!(json["uiTabToNodes"]["tab_a"], serde_json::json!(["n1"]));
        // groups: the node's group, with the loc name; bounds need both nodes in the set
        assert_eq!(json["uiGroups"].as_array().unwrap().len(), 1);
        assert_eq!(json["uiGroups"][0]["optionalDisplayName"], "Group");
        assert_eq!(json["uiGroups"][0]["colourHex"], "FF000A");
        assert_eq!(json["uiGroupBounds"].as_array().unwrap().len(), 1);
        // no catalogs in a tree
        assert!(json.get("allTechnologies").is_none());
        // set_b: only n3; the "other" group is relevant through its top left node but its bounds are cut
        let b = serde_json::to_value(assemble::build_tree(&tech, ctx, "set_b").unwrap()).unwrap();
        assert_eq!(b["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(b["uiGroupBounds"], serde_json::json!([]));
    });
}

#[test]
fn the_catalog_lists_every_technology_icon_and_effect_sorted() {
    let tech = folded();
    let files: Vec<String> = ["ui\\campaign ui\\technologies\\zz.png", "ui\\campaign ui\\technologies\\readme.txt", "UI\\Campaign UI\\Technologies\\ICON_ONE.png", "ui\\other\\x.png"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let paths = assemble::icon_paths(&tech, &files);
    assert_eq!(
        paths,
        [
            "ui\\campaign ui\\technologies\\icon_one.png",
            "ui\\campaign ui\\technologies\\icon_two.png",
            "ui\\campaign ui\\technologies\\icon_four.png",
            "ui\\campaign ui\\technologies\\zz.png",
            "ui\\campaign ui\\effect_bundles\\e1.png",
        ]
        .map(String::from),
        "technology icons first, files deduped case-insensitively, then effects of technologies"
    );
    with_ctx(|ctx| {
        let catalog = serde_json::to_value(assemble::build_catalog(&tech, ctx, &paths)).unwrap();
        let names: Vec<&str> = catalog["allTechnologies"].as_array().unwrap().iter().map(|t| t["localizedName"].as_str().unwrap()).collect();
        assert_eq!(names, ["Alpha tech", "First tech", "t3", "Zeta"]);
        let t1 = &catalog["allTechnologies"][1];
        assert_eq!(t1["researchPointsRequired"], 150);
        assert_eq!(t1["effects"][0]["value"], "9");
        let icons: Vec<&str> = catalog["allTechnologyIcons"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(icons, ["icon_four", "icon_one", "icon_two", "zz"]);
        assert_eq!(catalog["allTechnologyIcons"][1]["path"], "ui\\campaign ui\\technologies\\icon_one.png");
        // every effect: e1..e3, raw text (no value), sorted by text or key
        let effects: Vec<&str> = catalog["allEffects"].as_array().unwrap().iter().map(|e| e["effectKey"].as_str().unwrap()).collect();
        assert_eq!(effects, ["e3", "e1", "e2"].map(|s| s), "{catalog}");
        assert_eq!(catalog["allEffects"][1]["localizedKey"], "Gain %+n% speed");
        assert!(catalog["allEffects"][1].get("value").is_none());
    });
}

#[test]
fn the_save_queries_return_records_and_lookups() {
    let tech = folded();
    let map = locs();
    let get = |k: &str| map.get(k).cloned();
    let run = |kind: &str, keys: Option<&[&str]>| {
        let keys: Option<Vec<String>> = keys.map(|k| k.iter().map(|s| s.to_string()).collect());
        serde_json::to_value(query::run(&tech, &get, kind, keys.as_deref()).unwrap()).unwrap()
    };
    let rows = run("nodeRows", Some(&["n4", "n1", "zz"]));
    let keys: Vec<&String> = rows["rows"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["n1", "n4"], "table order, unknown keys left out");
    assert_eq!(rows["rows"]["n1"]["tier"], "4");
    assert_eq!(run("nodeRows", None)["rows"].as_object().unwrap().len(), 4);
    assert_eq!(run("setRows", Some(&["set_a"]))["rows"]["set_a"]["localised_name"], "Alpha");
    assert_eq!(run("linkRows", Some(&["n1|n2"]))["rows"]["n1|n2"]["visible_in_ui"], "0");
    assert_eq!(run("technologyRows", Some(&["t3"]))["rows"]["t3"]["research_points_required"], "10");
    assert_eq!(run("usedUniqueIndexes", None)["uniqueIndexes"], serde_json::json!(["7", "8", "9"]));
    assert_eq!(run("effectRows", Some(&["t1"]))["effectRows"]["t1"]["e1"]["value"], "9");
    assert_eq!(run("effectScopes", Some(&["e1", "e2"]))["effectScopes"], serde_json::json!({"e1": "scope_two", "e2": "faction_to_faction_own"}));
    let to_effects = run("technologyToEffects", Some(&["t1"]));
    assert_eq!(to_effects["technologyToEffects"]["t1"], serde_json::json!([{"effectKey": "e1", "value": "9"}, {"effectKey": "e2"}]));
    assert_eq!(run("uiTabToNodes", None)["uiTabToNodes"]["tab_a"], serde_json::json!(["n1", "n3"]));
    assert_eq!(run("uiGroups", Some(&["grp"]))["uiGroups"]["grp"]["colourBlue"], 10);
    let locs = run("locs", Some(&["technologies_onscreen_name_t1", "nope"]));
    assert_eq!(locs["locs"], serde_json::json!({"technologies_onscreen_name_t1": "First tech"}));
    let raw = run("rawLocs", Some(&["technologies_onscreen_name_t1"]));
    assert_eq!(raw["rawLocs"]["technologies_onscreen_name_t1"], "First {{tr:other_loc}}");
    assert!(query::run(&tech, &get, "nope", None).is_err());
}

#[test]
fn a_table_missing_the_first_name_column_falls_back_to_the_second_spelling() {
    let mut p = PackTables::default();
    table(&mut p, "technology_node_sets_tables", &["key", "localized_name"], &[&["s", "Spelled"]]);
    table(&mut p, "technology_ui_tabs_tables", &["key", "localised_name", "localized_name"], &[&["t", "", "ignored"]]);
    let mut raw = RawTech::default();
    raw.apply_pack(&p);
    let tech = Tech::new(raw);
    assert_eq!(tech.sets[0].localized_name.as_deref(), Some("Spelled"));
    assert_eq!(tech.raw.ui_tabs.get("t").unwrap().localized_name, None, "an existing empty column does not fall through");
}
