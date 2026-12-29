//! Unit tests of the Buildings views (S3d-2 part 2): one test per rule of `derive.ts`, the pending rows, the
//! validation, the catalog, the icon URLs and the clone sources.
use rayon::prelude::*;
use super::assemble::{build_data, tables_of};
use super::derive::*;
use super::extract::{table_index, BUILDINGS_TABLES};
use super::pending::*;
use super::types::*;
use super::view::*;
use super::{JsRecord, Num};
use crate::icons::normalize_icon_path;
use crate::skills::JsObject;
use crate::unit_viewer::extract::Chunk;
use std::collections::{HashMap, HashSet};

type RowSpec<'a> = &'a [(&'a str, &'a str)];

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

fn loc_map(loc: &[(&str, &str)]) -> HashMap<String, String> {
    loc.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn build(tables: &[Vec<Chunk>], loc: &HashMap<String, String>) -> BuiltBuildingsData {
    build_data(&tables_of(tables), &|k: &str| loc.get(k).cloned())
}

fn query(campaign: &str, region: &str) -> BuildingsRegionQuery {
    BuildingsRegionQuery { campaign: campaign.into(), region: region.into(), ..Default::default() }
}

/// Chain keys of a view, band by band.
fn chains_of(view: &BuildingsRegionView) -> Vec<(String, Vec<String>)> {
    view.bands.iter().map(|b| (b.set_key.clone(), b.columns.iter().map(|c| c.chain_key.clone()).collect())).collect()
}

fn level_keys(view: &BuildingsRegionView) -> Vec<String> {
    view.bands.iter().flat_map(|b| b.columns.iter().flat_map(|c| c.tiles.iter().map(|t| t.level_key.clone()))).collect()
}

/// A region with one secondary slot: two chains (one with availability), a horde-prefixed chain, a chain set.
fn base_world() -> Vec<Vec<Chunk>> {
    world(&[
        ("building_chains_tables", &[&[("key", "ca"), ("building_superchain", "sa"), ("optional_sort_order", "2")], &[("key", "cb"), ("optional_sort_order", "1")], &[("key", "cc"), ("optional_sort_order", "1")], &[("key", "wh_main_horde_x")]]),
        (
            "building_levels_tables",
            &[
                &[("level_name", "ca2"), ("chain", "ca"), ("level", "2"), ("primary_slot_building_building_level_requirement", "3")],
                &[("level_name", "ca1"), ("chain", "ca"), ("level", "1"), ("primary_slot_building_building_level_requirement", "1")],
                &[("level_name", "cb0"), ("chain", "cb"), ("level", "0")],
                &[("level_name", "cc1"), ("chain", "cc"), ("level", "1")],
                &[("level_name", "hx1"), ("chain", "wh_main_horde_x"), ("level", "1")],
            ],
        ),
        (
            "building_culture_variants_tables",
            &[
                &[("building", "ca1"), ("culture", "emp"), ("icon", "A.png")],
                &[("building", "ca2"), ("culture", "emp")],
                &[("building", "cb0"), ("culture", "chs")],
                &[("building", "cc1"), ("culture", "")],
                &[("building", "hx1"), ("culture", "")],
            ],
        ),
        ("building_sets_tables", &[&[("key", "s1"), ("sort_order", "1")], &[("key", "s2"), ("sort_order", "0"), ("show_in_ui", "false")]]),
        (
            "building_set_to_building_junctions_tables",
            &[&[("building_chain", "ca"), ("building_set", "s1")], &[("building_chain", "cb"), ("building_set", "s1")], &[("building_chain", "cc"), ("building_set", "s2")], &[("building_level", "hx1"), ("building_set", "s1")]],
        ),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t1"), ("chain", "ca")], &[("slot_template", "t1"), ("chain", "cb")], &[("slot_template", "t1"), ("chain", "cc")], &[("slot_template", "t1"), ("chain", "wh_main_horde_x")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "main"), ("region", "r1"), ("slot_template", "t1"), ("slot_type", "secondary")]]),
        ("building_upgrades_junction_tables", &[&[("from", "ca1"), ("to", "ca2")]]),
        ("cultures_tables", &[&[("key", "emp")], &[("key", "chs")]]),
        ("cultures_subcultures_tables", &[&[("subculture", "sub_emp"), ("culture", "emp")]]),
        ("factions_tables", &[&[("key", "f_emp"), ("subculture", "sub_emp")]]),
    ])
}

#[test]
fn board_mode_defaults_from_the_foreign_slot_type() {
    let mut q = query("main", "r1");
    assert_eq!(q.board_mode(), BuildingsBoardMode::Normal);
    q.foreign_slot_type = Some("T".into());
    assert_eq!(q.board_mode(), BuildingsBoardMode::Undercity);
    q.foreign_slot_type = Some(String::new());
    assert_eq!(q.board_mode(), BuildingsBoardMode::Normal);
    q.mode = Some(BuildingsBoardMode::Horde);
    q.foreign_slot_type = Some("T".into());
    assert_eq!(q.board_mode(), BuildingsBoardMode::Horde, "mode is authoritative");
}

#[test]
fn roman_numerals() {
    assert_eq!(to_roman(0.0), "");
    assert_eq!(to_roman(f64::NAN), "");
    assert_eq!(to_roman(4.0), "IV");
    assert_eq!(to_roman(1994.0), "MCMXCIV");
    assert_eq!(to_roman(3.9), "III");
}

#[test]
fn the_region_board_offers_permitted_chains_without_the_legacy_horde_chains() {
    let d = build(&base_world(), &HashMap::new());
    let mut q = query("main", "r1");
    q.culture = Some("emp".into());
    let v = resolve_region_buildings(&d, &q);
    // ca (emp variants) in s1; cb is chaos only (another culture, hidden); cc sits in the hidden set s2; the horde chain is banned
    assert_eq!(chains_of(&v), [("s1".to_string(), vec!["ca".to_string()])]);
    assert_eq!(level_keys(&v), ["ca1", "ca2"]);
    assert_eq!(v.slot_templates.len(), 1);
    // the sources say why a chain is there
    assert_eq!(v.bands[0].columns[0].sources, ["slot_template:t1"]);
    // with the toggles the others appear
    q.include_other_culture_chains = Some(true);
    q.include_levels_without_variant = Some(true);
    q.include_hidden_sets = Some(true);
    let v = resolve_region_buildings(&d, &q);
    assert_eq!(chains_of(&v), [("s2".to_string(), vec!["cc".to_string()]), ("s1".to_string(), vec!["cb".to_string(), "ca".to_string()])]);
}

#[test]
fn tiles_carry_tier_row_roman_and_loc() {
    let d = build(&base_world(), &loc_map(&[("building_culture_variants_name_ca1emp", "Camp One")]));
    let mut q = query("main", "r1");
    q.culture = Some("emp".into());
    let v = resolve_region_buildings(&d, &q);
    let tiles = &v.bands[0].columns[0].tiles;
    // a secondary building sits on the row of the primary level it requires; level 0-based roman numerals
    assert_eq!((tiles[0].tier_row, tiles[1].tier_row), (Num(0.0), Num(2.0)));
    assert_eq!((tiles[0].roman_numeral.as_str(), tiles[1].roman_numeral.as_str()), ("II", "III"));
    assert_eq!(tiles[0].title, "Camp One");
    assert_eq!(tiles[1].title, "ca2", "the key stands in for a missing name");
    assert_eq!(tiles[0].icon_path.as_deref(), Some("A.png"));
    assert_eq!(tiles[0].variant_count, Num(1.0));
    assert_eq!(tiles[0].slot_types.as_deref(), Some(&["secondary".to_string()][..]));
    assert_eq!(tiles[0].slot_templates.as_deref(), Some(&["t1".to_string()][..]));
    // the upgrade junction gives the edge, no implicit one is added over it
    assert_eq!(v.edges.len(), 1);
    assert!(!v.edges[0].is_implicit && v.edges[0].raw.is_some());
}

#[test]
fn chains_without_a_variant_and_unbanded_levels_follow_the_toggles() {
    let mut t = base_world();
    // a level with no variant and a chain no set binds
    let at = table_index("building_levels_tables").unwrap();
    t[at].push(Chunk { cols: vec!["level_name".into(), "chain".into(), "level".into()], data: vec![vec!["cd1".into()], vec!["cd".into()], vec!["1".into()]], rows: 1, origin: None });
    let at = table_index("building_chains_tables").unwrap();
    t[at].push(Chunk { cols: vec!["key".into()], data: vec![vec!["cd".into()]], rows: 1, origin: None });
    let at = table_index("slot_template_permitted_building_chains_tables").unwrap();
    t[at].push(Chunk { cols: vec!["slot_template".into(), "chain".into()], data: vec![vec!["t1".into()], vec!["cd".into()]], rows: 1, origin: None });
    let d = build(&t, &HashMap::new());
    let mut q = query("main", "r1");
    assert!(!level_keys(&resolve_region_buildings(&d, &q)).contains(&"cd1".to_string()));
    q.include_levels_without_variant = Some(true);
    assert!(!level_keys(&resolve_region_buildings(&d, &q)).contains(&"cd1".to_string()), "still no band");
    q.include_unbanded_levels = Some(true);
    let v = resolve_region_buildings(&d, &q);
    let unassigned = v.bands.iter().find(|b| b.set_key == NO_SET_KEY).expect("the unassigned band");
    assert_eq!(unassigned.localized_name, "Unassigned");
    assert_eq!(v.bands.last().unwrap().set_key, NO_SET_KEY, "it sorts last");
    assert!(unassigned.columns[0].tiles[0].has_no_variant);
}

#[test]
fn a_chain_the_availability_sets_name_must_match_the_query() {
    let mut t = base_world();
    let extra = world(&[
        ("building_chain_availability_sets_tables", &[&[("building_chain", "ca"), ("id", "5")]]),
        ("building_chain_availabilities_tables", &[&[("id", "1"), ("set_id", "5"), ("sub_culture", "sub_emp")], &[("id", "2"), ("set_id", "5"), ("faction", "f_other"), ("campaign", "other")]]),
    ]);
    for (i, chunks) in extra.into_iter().enumerate() {
        t[i].extend(chunks);
    }
    let d = build(&t, &HashMap::new());
    let mut q = query("main", "r1");
    let names = |q: &BuildingsRegionQuery| chains_of(&resolve_region_buildings(&d, q)).into_iter().flat_map(|(_, c)| c).collect::<Vec<_>>();
    assert!(names(&q).contains(&"ca".to_string()), "no culture: the subculture row names a culture-less query through nothing, so it matches");
    q.culture = Some("chs".into());
    q.include_other_culture_chains = Some(true);
    assert!(!names(&q).contains(&"ca".to_string()), "the subculture belongs to another culture");
    q.culture = Some("emp".into());
    assert!(names(&q).contains(&"ca".to_string()));
    // the second row names a faction of another campaign; the first still matches, so a campaign change keeps it
    q.campaign = "elsewhere".into();
    assert!(names(&q).is_empty(), "the region slots belong to campaign main");
}

#[test]
fn a_chain_without_any_availability_set_is_retired_unless_a_slot_names_it() {
    // cc has no availability set and is reached through a chain set: retired; ca is named directly: kept
    let t = world(&[
        ("building_chains_tables", &[&[("key", "ca")], &[("key", "cb")]]),
        ("building_levels_tables", &[&[("level_name", "ca1"), ("chain", "ca"), ("level", "1")], &[("level_name", "cb1"), ("chain", "cb"), ("level", "1")]]),
        ("building_culture_variants_tables", &[&[("building", "ca1")], &[("building", "cb1")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "ca"), ("building_set", "s")], &[("building_chain", "cb"), ("building_set", "s")]]),
        ("building_chain_sets_tables", &[&[("key", "cs")]]),
        ("building_chain_set_items_tables", &[&[("set", "cs"), ("chain", "cb")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "ca")], &[("slot_template", "t"), ("chain_set", "cs")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    let keys = |q: &BuildingsRegionQuery| level_keys(&resolve_region_buildings(&d, q));
    assert_eq!(keys(&q), ["ca1"]);
    q.include_chains_without_availability = Some(true);
    assert_eq!(keys(&q), ["ca1", "cb1"]);
    // the horde board never retires one
    q.include_chains_without_availability = None;
    q.mode = Some(BuildingsBoardMode::Horde);
    assert_eq!(keys(&q), [] as [&str; 0], "a horde board has no slots here");
}

#[test]
fn chain_sets_inherit_and_remove_rows_win() {
    let t = world(&[
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain_set", "child")]]),
        ("building_chains_tables", &[&[("key", "a")], &[("key", "b")], &[("key", "z")], &[("key", "c1"), ("building_superchain", "sc")], &[("key", "c2"), ("building_superchain", "sc")], &[("key", "gone")]]),
        ("building_chain_sets_tables", &[&[("key", "child"), ("parent_set", "parent")], &[("key", "parent")]]),
        (
            "building_chain_set_items_tables",
            &[
                &[("set", "parent"), ("chain", "a")],
                &[("set", "parent"), ("chain", "b")],
                &[("set", "parent"), ("super_chain", "sc")],
                &[("set", "parent"), ("chain", "gone")],
                &[("set", "child"), ("chain", "a"), ("remove", "true")],
                &[("set", "child"), ("chain", "gone"), ("remove", "true")],
                &[("set", "child"), ("chain", "a")],
                &[("set", "child"), ("chain", "z")],
            ],
        ),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
        ("building_levels_tables", &[&[("level_name", "a1"), ("chain", "a")], &[("level_name", "b1"), ("chain", "b")], &[("level_name", "z1"), ("chain", "z")], &[("level_name", "c11"), ("chain", "c1")], &[("level_name", "c21"), ("chain", "c2")], &[("level_name", "g1"), ("chain", "gone")]]),
        ("building_culture_variants_tables", &[&[("building", "a1")], &[("building", "b1")], &[("building", "z1")], &[("building", "c11")], &[("building", "c21")], &[("building", "g1")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "a"), ("building_set", "s")], &[("building_chain", "b"), ("building_set", "s")], &[("building_chain", "z"), ("building_set", "s")], &[("building_chain", "c1"), ("building_set", "s")], &[("building_chain", "c2"), ("building_set", "s")], &[("building_chain", "gone"), ("building_set", "s")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    q.include_chains_without_availability = Some(true);
    let v = resolve_region_buildings(&d, &q);
    // the parent's chains, the child's remove rows applied on top (a re-added chain is back), then its own: a, c1 and c2
    // sit in the order the JS Set gives them (b, c1, c2, then the re-added a, then z); columns sort by key
    let columns: Vec<String> = v.bands.iter().flat_map(|b| b.columns.iter().map(|c| c.chain_key.clone())).collect();
    assert_eq!(columns, ["a", "b", "c1", "c2", "z"]);
}

#[test]
fn remove_rows_run_after_every_add() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "a"), ("building_superchain", "sa")], &[("key", "b")]]),
        ("building_levels_tables", &[&[("level_name", "a1"), ("chain", "a")], &[("level_name", "b1"), ("chain", "b")]]),
        ("building_culture_variants_tables", &[&[("building", "a1")], &[("building", "b1")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "a"), ("building_set", "s")], &[("building_chain", "b"), ("building_set", "s")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "a"), ("remove", "true")], &[("slot_template", "t"), ("super_chain", "sa")], &[("slot_template", "t"), ("chain", "b")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    assert_eq!(level_keys(&resolve_region_buildings(&d, &query("m", "r"))), ["b1"], "the remove row is not undone by the later add");
}

#[test]
fn variants_pick_the_most_specific_and_a_later_tie_wins() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")]]),
        ("building_levels_tables", &[&[("level_name", "l"), ("chain", "c"), ("level", "1")]]),
        (
            "building_culture_variants_tables",
            &[
                &[("building", "l"), ("culture", "emp"), ("icon", "first.png")],
                &[("building", "l"), ("culture", "chs"), ("icon", "later.png")],
                &[("building", "l"), ("culture", ""), ("subculture", ""), ("faction", ""), ("icon", "generic.png")],
                &[("building", "l"), ("culture", "emp"), ("subculture", "sub_emp"), ("icon", "sub.png")],
            ],
        ),
        ("cultures_subcultures_tables", &[&[("subculture", "sub_emp"), ("culture", "emp")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_set", "s")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let icon = |q: &BuildingsRegionQuery| {
        let v = resolve_region_buildings(&d, q);
        let tile = &v.bands[0].columns[0].tiles[0];
        (tile.icon_path.clone().unwrap(), tile.variant_count.0)
    };
    let mut q = query("m", "r");
    q.culture = Some("emp".into());
    assert_eq!(icon(&q), ("sub.png".to_string(), 3.0), "no subculture picked: the row's subculture belongs to the culture; chaos is out");
    q.subculture = Some("other".into());
    assert_eq!(icon(&q), ("first.png".to_string(), 2.0), "the subculture row is out; the culture row beats the generic one");
    q.culture = None;
    q.subculture = None;
    // with no culture picked the three non-pinned-column rows tie and the later one wins; the subculture row is more specific
    assert_eq!(icon(&q), ("sub.png".to_string(), 4.0));
    let mut tie = query("m", "r");
    tie.faction = Some("nobody".into());
    assert_eq!(icon(&tie).1, 4.0);
}

#[test]
fn a_disabling_variant_bites_only_when_every_pinned_column_was_pinned() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")]]),
        ("building_levels_tables", &[&[("level_name", "l"), ("chain", "c"), ("level", "1")]]),
        ("building_culture_variants_tables", &[&[("building", "l"), ("culture", "emp")], &[("building", "l"), ("culture", "emp"), ("subculture", "mid"), ("disables", "true")]]),
        ("cultures_subcultures_tables", &[&[("subculture", "mid"), ("culture", "emp")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_set", "s")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    q.culture = Some("emp".into());
    let v = resolve_region_buildings(&d, &q);
    assert!(v.disabled_levels.is_empty() && level_keys(&v) == ["l"], "the culture alone does not pin the subculture");
    q.subculture = Some("mid".into());
    let v = resolve_region_buildings(&d, &q);
    assert_eq!(v.disabled_levels.len(), 1);
    assert_eq!(v.disabled_levels[0].level_key, "l");
    assert!(level_keys(&v).is_empty());
}

#[test]
fn the_chain_binding_beats_the_level_binding_and_exclude_removes_a_set() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")], &[("key", "d")]]),
        ("building_levels_tables", &[&[("level_name", "l"), ("chain", "c"), ("level", "1")], &[("level_name", "m"), ("chain", "d"), ("level", "1")]]),
        ("building_culture_variants_tables", &[&[("building", "l")], &[("building", "m")]]),
        (
            "building_set_to_building_junctions_tables",
            &[&[("building_level", "l"), ("building_set", "level_set")], &[("building_chain", "c"), ("building_set", "chain_set")], &[("building_level", "m"), ("building_set", "level_set")], &[("building_chain", "d"), ("building_set", "level_set"), ("exclude", "true")]],
        ),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")], &[("slot_template", "t"), ("chain", "d")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    q.include_unbanded_levels = Some(true);
    let v = resolve_region_buildings(&d, &q);
    let by: HashMap<String, Vec<String>> = chains_of(&v).into_iter().collect();
    assert_eq!(by["chain_set"], ["c"]);
    assert_eq!(by[NO_SET_KEY], ["d"], "the exclude row removed the only set");
    assert!(!by.contains_key("level_set"));
}

#[test]
fn settlement_chains_hide_their_ruin_and_number_from_their_own_level() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "set_c")]]),
        ("building_levels_tables", &[&[("level_name", "s0"), ("chain", "set_c"), ("level", "0")], &[("level_name", "s1"), ("chain", "set_c"), ("level", "1")], &[("level_name", "s2"), ("chain", "set_c"), ("level", "2")]]),
        ("building_culture_variants_tables", &[&[("building", "s0")], &[("building", "s1")], &[("building", "s2")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "set_c"), ("building_set", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "set_c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "primary")]]),
        ("settlement_type_to_building_chains_junctions_tables", &[&[("building_chain", "set_c"), ("settlement_type", "major")]]),
        ("settlement_types_tables", &[&[("key", "major")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    let v = resolve_region_buildings(&d, &q);
    assert_eq!(level_keys(&v), ["s1", "s2"]);
    let tiles = &v.bands[0].columns[0].tiles;
    assert_eq!((tiles[0].roman_numeral.as_str(), tiles[0].tier_row, tiles[1].tier_row), ("I", Num(0.0), Num(1.0)));
    assert!(tiles[0].is_settlement_or_port);
    assert_eq!(v.settlement_type_options.iter().map(|o| o.key.as_str()).collect::<Vec<_>>(), ["major"]);
    assert!(!v.settlement_type_disabled);
    q.include_ruin_levels = Some(true);
    let v = resolve_region_buildings(&d, &q);
    assert_eq!(level_keys(&v), ["s0", "s1", "s2"]);
    assert!(v.bands[0].columns[0].tiles[0].is_ruin);
    // a picked settlement type narrows the board to the chains bound to it; the implicit edges chain the levels
    q.settlement_type = Some("other".into());
    assert!(level_keys(&resolve_region_buildings(&d, &q)).is_empty());
    q.settlement_type = Some("major".into());
    let v = resolve_region_buildings(&d, &q);
    assert_eq!(v.edges.iter().map(|e| (e.from_level_key.as_str(), e.to_level_key.as_str(), e.is_implicit)).collect::<Vec<_>>(), [("s0", "s1", true), ("s1", "s2", true)]);
}

#[test]
fn implicit_edges_stand_down_where_the_junction_has_spoken() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")]]),
        (
            "building_levels_tables",
            &[&[("level_name", "l1"), ("chain", "c"), ("level", "1")], &[("level_name", "l2"), ("chain", "c"), ("level", "2")], &[("level_name", "l2a"), ("chain", "c"), ("level", "2")], &[("level_name", "l3"), ("chain", "c"), ("level", "3")]],
        ),
        ("building_culture_variants_tables", &[&[("building", "l1")], &[("building", "l2")], &[("building", "l2a")], &[("building", "l3")]]),
        ("building_upgrades_junction_tables", &[&[("from", "l3"), ("to", "l1")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_set", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let v = resolve_region_buildings(&d, &query("m", "r"));
    // the inverted junction row is flipped; l1 and l3 are explicit ends, l2 -> l2a is a same-level pair
    let edges: Vec<(String, String, bool)> = v.edges.iter().map(|e| (e.from_level_key.clone(), e.to_level_key.clone(), e.is_implicit)).collect();
    assert_eq!(edges[0], ("l1".to_string(), "l3".to_string(), false));
    assert_eq!(v.edges[0].raw.as_ref().unwrap(), &Upgrade { from: "l3".into(), to: "l1".into() });
    assert_eq!(edges.len(), 1, "l1 and l3 are spoken for; l2/l2a share a level number: {edges:?}");
}

#[test]
fn horde_boards_number_from_zero_and_report_cultures_without_chains() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "wh_main_horde_p")], &[("key", "wh_main_horde_s")]]),
        (
            "building_levels_tables",
            &[&[("level_name", "p0"), ("chain", "wh_main_horde_p"), ("level", "0")], &[("level_name", "p1"), ("chain", "wh_main_horde_p"), ("level", "1")], &[("level_name", "sec"), ("chain", "wh_main_horde_s"), ("level", "0"), ("primary_slot_building_building_level_requirement", "1")]],
        ),
        ("building_culture_variants_tables", &[&[("building", "p0"), ("culture", "chs")], &[("building", "p1"), ("culture", "chs")], &[("building", "sec"), ("culture", "chs")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "wh_main_horde_p"), ("building_set", "x")], &[("building_chain", "wh_main_horde_s"), ("building_set", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "hp"), ("chain", "wh_main_horde_p")], &[("slot_template", "hs"), ("chain", "wh_main_horde_s")]]),
        (
            "military_force_type_horde_details_tables",
            &[&[("force_type", "f"), ("primary_slot_template", "hp"), ("primary_slot_type", "horde_primary"), ("secondary_slot_template", "hs"), ("secondary_slot_type", "horde_secondary")]],
        ),
        ("cultures_tables", &[&[("key", "chs")], &[("key", "emp")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("main", "");
    q.mode = Some(BuildingsBoardMode::Horde);
    q.culture = Some("chs".into());
    let v = resolve_region_buildings(&d, &q);
    let tiles: Vec<&BuildingsTile> = v.bands.iter().flat_map(|b| b.columns.iter().flat_map(|c| c.tiles.iter())).collect();
    let by_key: HashMap<&str, &&BuildingsTile> = tiles.iter().map(|t| (t.level_key.as_str(), t)).collect();
    assert!(!by_key["p0"].is_ruin && !by_key["p0"].is_settlement_or_port, "no ruin on a horde board");
    assert_eq!((by_key["p0"].tier_row, by_key["p1"].tier_row, by_key["sec"].tier_row), (Num(0.0), Num(1.0), Num(1.0)));
    assert_eq!(by_key["p0"].roman_numeral, "I");
    assert!(v.settlement_type_disabled && v.settlement_type_options.is_empty());
    assert_eq!(resolve_cultures_without_chains(&d, &q), ["emp"]);
    q.mode = Some(BuildingsBoardMode::Normal);
    assert!(resolve_cultures_without_chains(&d, &q).is_empty(), "horde boards only");
}

#[test]
fn foreign_slot_types_list_the_values_their_buildings_name() {
    let t = world(&[
        ("slot_sets_tables", &[&[("key", "s1"), ("type", "UNDER")]]),
        ("slot_set_items_tables", &[&[("id", "1"), ("slot_set", "s1"), ("slot_template", "ft"), ("slot_type", "foreign")], &[("id", "2"), ("slot_set", "s1"), ("slot_template", "ft2"), ("slot_type", "foreign")]]),
        ("building_chains_tables", &[&[("key", "fc")]]),
        ("building_levels_tables", &[&[("level_name", "fc1"), ("chain", "fc"), ("level", "0")]]),
        ("building_culture_variants_tables", &[&[("building", "fc1"), ("culture", "b_cult"), ("subculture", "sb"), ("faction", "z_f")], &[("building", "fc1"), ("culture", "a_cult")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "ft"), ("chain", "fc")]]),
        ("building_chain_availability_sets_tables", &[&[("building_chain", "fc"), ("id", "9")]]),
        ("building_chain_availabilities_tables", &[&[("id", "1"), ("set_id", "9"), ("faction", "a_f"), ("culture", "")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let types = resolve_foreign_slot_types(&d);
    assert_eq!(types.len(), 1);
    assert_eq!(types[0].key, "UNDER");
    assert_eq!(types[0].localized_name, "UNDER");
    assert_eq!(types[0].slot_templates, ["ft", "ft2"]);
    assert_eq!((types[0].cultures.clone(), types[0].subcultures.clone(), types[0].factions.clone()), (vec!["a_cult".to_string(), "b_cult".to_string()], vec!["sb".to_string()], vec!["a_f".to_string(), "z_f".to_string()]));
    // the board of the type: a foreign slot, no settlement type
    let mut q = query("main", "");
    q.mode = Some(BuildingsBoardMode::Undercity);
    q.foreign_slot_type = Some("UNDER".into());
    let v = resolve_region_buildings(&d, &q);
    assert!(v.settlement_type_disabled);
    assert_eq!(v.slot_templates.iter().map(|s| s.slot_template.as_str()).collect::<Vec<_>>(), ["ft", "ft2"]);
    assert!(v.slot_templates.iter().all(|s| s.is_foreign_slot == Some(true) && s.slot_set.as_deref() == Some("s1") && s.region.is_empty()));
}

#[test]
fn max_slot_count_reads_the_primary_buildings_level() {
    let t = world(&[
        ("building_levels_tables", &[&[("level_name", "p2"), ("chain", "pc"), ("level", "2")], &[("level_name", "x"), ("chain", "other"), ("level", "2")]]),
        ("campaign_building_chain_slot_unlocks_tables", &[&[("building_chain", "pc"), ("level", "2"), ("active_slot_count", "5")], &[("building_chain", "pc"), ("level", "1"), ("active_slot_count", "3")]]),
    ]);
    let d = build(&t, &HashMap::new());
    assert_eq!(resolve_max_building_slot_count(&d, Some("p2")), Some(Num(5.0)));
    assert_eq!(resolve_max_building_slot_count(&d, Some("x")), None);
    assert_eq!(resolve_max_building_slot_count(&d, Some("")), None);
    assert_eq!(resolve_max_building_slot_count(&d, None), None);
}

#[test]
fn recruitment_is_reported_where_a_chain_unlocks_it_first() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")]]),
        ("building_levels_tables", &[&[("level_name", "l1"), ("chain", "c"), ("level", "1")], &[("level_name", "l2"), ("chain", "c"), ("level", "2")]]),
        ("building_culture_variants_tables", &[&[("building", "l1")], &[("building", "l2")]]),
        ("building_units_allowed_tables", &[&[("key", "1"), ("building", "l1"), ("unit", "u1")], &[("key", "2"), ("building", "l2"), ("unit", "u1")], &[("key", "3"), ("building", "l2"), ("unit", "u2")], &[("key", "4"), ("building", "l2"), ("unit", "u3"), ("faction", "f_x")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_set", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let mut q = query("m", "r");
    q.faction = Some("f_y".into());
    let v = resolve_region_buildings(&d, &q);
    let tiles = &v.bands[0].columns[0].tiles;
    assert_eq!(tiles[0].recruitable.iter().map(|u| u.unit_key.as_str()).collect::<Vec<_>>(), ["u1"]);
    assert_eq!(tiles[1].recruitable.iter().map(|u| u.unit_key.as_str()).collect::<Vec<_>>(), ["u2"], "u1 was unlocked lower down, u3 is another faction's");
    assert_eq!(tiles[1].recruitable_rows.as_ref().unwrap().iter().map(|u| u.unit_key.as_str()).collect::<Vec<_>>(), ["u1", "u2"]);
}

#[test]
fn decorating_gives_urls_by_the_normalised_path_and_the_clone_sources() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "c")]]),
        ("building_levels_tables", &[&[("level_name", "l1"), ("chain", "c"), ("level", "1")]]),
        ("building_culture_variants_tables", &[&[("building", "l1"), ("culture", "emp"), ("icon", "Icon_One.PNG")]]),
        ("building_effects_junction_tables", &[&[("building", "l1"), ("effect", "e"), ("effect_scope", "s"), ("value", "1")]]),
        ("effects_tables", &[&[("effect", "e"), ("icon", "Fx/Spend.png")]]),
        ("building_set_to_building_junctions_tables", &[&[("building_chain", "c"), ("building_set", "x")]]),
        ("slot_template_permitted_building_chains_tables", &[&[("slot_template", "t"), ("chain", "c")]]),
        ("start_pos_region_slot_templates_tables", &[&[("campaign", "m"), ("region", "r"), ("slot_template", "t"), ("slot_type", "secondary")]]),
    ]);
    let mut d = build(&t, &HashMap::new());
    d.clone_source_pack_paths = Some(BuildingsCloneSourcePackPaths {
        levels: [("l1".to_string(), "lvl.pack".to_string())].into_iter().collect::<Vec<_>>().iter().fold(JsRecord::new(), |mut r, (k, v)| {
            r.insert(k, v.clone());
            r
        }),
        culture_variants: JsRecord::new(),
        sets: JsRecord::new(),
    });
    let mut q = query("m", "r");
    q.culture = Some("emp".into());
    let mut v = resolve_region_buildings(&d, &q);
    let mut by_base = JsRecord::new();
    by_base.insert("icon_one", "UI\\Buildings\\Icons\\Icon_One.png".to_string());
    // the effect icon cell spells the folder with a slash: only the normalised path finds it
    let loaded: HashSet<String> = ["ui\\buildings\\icons\\icon_one.png", "ui\\campaign ui\\effect_bundles\\fx\\spend.png", "ui\\skins\\default\\building_frame.png"].iter().map(|s| s.to_string()).collect();
    let ctx = DecorateCtx { icons: IconUrls { loaded: &loaded, generation: 7 }, icon_path_by_base_name: &by_base, clone_paths: d.clone_source_pack_paths.as_ref(), db_pack_path: "db.pack" };
    decorate_view(&mut v, &ctx);
    let tile = &v.bands[0].columns[0].tiles[0];
    assert_eq!(tile.icon_url.as_deref(), Some("whmm://icon/7/ui%5Cbuildings%5Cicons%5Cicon_one.png"));
    assert_eq!(tile.effects[0].icon_url.as_deref(), Some("whmm://icon/7/ui%5Ccampaign%20ui%5Ceffect_bundles%5Cfx%5Cspend.png"));
    assert_eq!(v.building_frame_url.as_deref(), Some("whmm://icon/7/ui%5Cskins%5Cdefault%5Cbuilding_frame.png"));
    assert_eq!(tile.clone_source_pack_path.as_deref(), Some("lvl.pack"));
    assert_eq!(v.bands[0].clone_source_pack_path.as_deref(), Some("db.pack"), "no pack claims the set: the vanilla db.pack");
    let _ = normalize_icon_path;
}

#[test]
fn the_catalog_lists_the_options_and_only_loaded_icons() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "zb")], &[("key", "Za")], &[("key", "a2")]]),
        ("building_culture_variants_tables", &[&[("building", "l"), ("culture", "emp")]]),
        ("armed_citizenry_unit_groups_tables", &[&[("unit_group", "g1")], &[("unit_group", "g2")]]),
        ("main_units_tables", &[&[("unit", "u1"), ("land_unit", "")]]),
        ("armed_citizenry_units_to_unit_groups_junctions_tables", &[&[("id", "1"), ("unit_group", "g1"), ("unit", "u1")], &[("id", "2"), ("unit_group", "g2"), ("unit", "u1")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let loaded: HashSet<String> = ["ui\\buildings\\icons\\b_icon.png", "ui\\buildings\\icons\\a_icon.png"].iter().map(|s| s.to_string()).collect();
    let paths: Vec<String> = ["UI\\Buildings\\Icons\\B_Icon.png", "ui\\buildings\\icons\\a_icon.png", "ui\\buildings\\icons\\missing.png"].iter().map(|s| s.to_string()).collect();
    let c = build_catalog(&d, &paths, &IconUrls { loaded: &loaded, generation: 3 });
    assert_eq!(c.chain_keys, ["Za", "a2", "zb"], "code unit order");
    assert_eq!(c.building_icons.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["a_icon", "b_icon"], "sorted by name; the unloaded icon is gone");
    assert_eq!(c.unit_groups_by_unit.get("u1").unwrap(), &["g1", "g2"]);
    assert_eq!(c.culture_variants_by_building.get("l").unwrap().len(), 1);
    let json = serde_json::to_value(&c).unwrap();
    assert!(json.get("dbPackPath").is_none() && json.get("tableSchemas").is_none());
}

fn pending(rows: &[(&str, &str, &[(&str, &str)], Option<&str>)]) -> BuildingsPendingRows {
    let mut out: Vec<(String, Vec<BuildingsPendingRow>)> = Vec::new();
    for (table, id, values, origin) in rows {
        let row = BuildingsPendingRow {
            id: id.to_string(),
            values: JsObject(values.iter().map(|(c, v)| (c.to_string(), v.to_string())).collect()),
            origin: origin.map(str::to_string),
        };
        match out.iter_mut().find(|(t, _)| t == table) {
            Some((_, list)) => list.push(row),
            None => out.push((table.to_string(), vec![row])),
        }
    }
    JsObject(out)
}

#[test]
fn pending_rows_rebuild_the_data_and_leave_the_base_alone() {
    let tables = base_world();
    let loc = loc_map(&[("building_chains_encyclopedia_name_ca", "Chain A")]);
    let base = build(&tables, &loc);
    let rows = pending(&[
        ("building_levels_tables", "r1", &[("level_name", "ca3"), ("chain", "ca"), ("level", "3")], Some("addBuilding")),
        ("building_culture_variants_tables", "r2", &[("building", "ca3"), ("culture", "emp"), ("icon", "n.png")], None),
        (LOC_TABLE, "r3", &[("key", " building_culture_variants_name_ca3emp "), ("text", "New One")], None),
        (LOC_TABLE, "r4", &[("key", "building_chains_encyclopedia_name_ca"), ("text", "")], None),
        ("start_pos_region_slot_templates_tables", "r5", &[("campaign", "main"), ("region", "r1"), ("slot_template", "tz"), ("slot_type", "x")], None),
    ]);
    let derived = apply_pending(&tables_of(&tables), &loc, &rows).expect("applicable rows");
    assert_eq!(derived.level_keys_by_chain.get("ca").unwrap(), &["ca1", "ca2", "ca3"]);
    assert_eq!(derived.variant_loc.get("ca3|emp||").unwrap().name.as_deref(), Some("New One"));
    assert_eq!(derived.chains.get("ca").unwrap().localized_name, "ca", "an empty pending text overrides and the key stands in");
    assert!(derived.region_slot_templates.get("main|r1").unwrap().iter().all(|s| s.slot_template != "tz"), "start_pos rows are immutable");
    assert_eq!(base.level_keys_by_chain.get("ca").unwrap(), &["ca1", "ca2"]);
    assert_eq!(base.chains.get("ca").unwrap().localized_name, "Chain A");
    // the new level shows on the board of the derived data only
    let mut q = query("main", "r1");
    q.culture = Some("emp".into());
    assert!(level_keys(&resolve_region_buildings(&derived, &q)).contains(&"ca3".to_string()));
    assert!(!level_keys(&resolve_region_buildings(&base, &q)).contains(&"ca3".to_string()));
}

#[test]
fn only_start_pos_rows_or_no_rows_keep_the_base_data() {
    let tables = base_world();
    let none: BuildingsPendingRows = JsObject(Vec::new());
    assert!(apply_pending(&tables_of(&tables), &HashMap::new(), &none).is_none());
    let only_startpos = pending(&[("start_pos_regions_tables", "r1", &[("region", "x")], None)]);
    assert!(apply_pending(&tables_of(&tables), &HashMap::new(), &only_startpos).is_none());
    // an unknown table still counts as applicable (the build runs and gives the same data)
    let unknown = pending(&[("not_a_buildings_table", "r1", &[("a", "b")], None)]);
    let d = apply_pending(&tables_of(&tables), &HashMap::new(), &unknown).expect("a rebuild");
    assert_eq!(serde_json::to_string(&d).unwrap(), serde_json::to_string(&build(&tables, &HashMap::new())).unwrap());
}

#[test]
fn validation_reports_each_kind_against_the_base_data() {
    let base = build(&base_world(), &HashMap::new());
    let rows = pending(&[
        ("building_levels_tables", "n1", &[("level_name", "ca1"), ("chain", "nochain"), ("level", "1"), ("building_instance_key", "ghost")], Some("addBuilding")),
        ("building_levels_tables", "n2", &[("level_name", "ca2"), ("chain", "ca")], Some("shiftBuildingLevel")),
        ("building_levels_tables", "n3", &[("level_name", ""), ("chain", "ca")], None),
        ("building_levels_tables", "n4", &[("level_name", "fresh"), ("chain", "ca")], None),
        ("building_levels_tables", "n5", &[("level_name", "fresh"), ("chain", "ca")], None),
        ("building_upgrades_junction_tables", "n6", &[("from", "fresh"), ("to", "nowhere")], None),
        ("building_chains_tables", "n7", &[("key", "newchain")], None),
        ("building_set_to_building_junctions_tables", "n8", &[("building_chain", "newchain"), ("building_level", ""), ("building_set", "s9")], None),
        (LOC_TABLE, "n9", &[("key", ""), ("text", "x")], None),
    ]);
    let issues = validate_rows(&base, &rows);
    let got: Vec<(String, String, BuildingsRowIssueKind)> = issues.iter().map(|i| (i.row_id.clone(), i.column.clone(), i.kind)).collect();
    use BuildingsRowIssueKind::*;
    assert_eq!(
        got,
        [
            ("n1".to_string(), "level_name".to_string(), OverridesExisting),
            ("n1".to_string(), "chain".to_string(), DanglingReference),
            ("n1".to_string(), "building_instance_key".to_string(), DanglingReference),
            ("n3".to_string(), "level_name".to_string(), MissingKey),
            ("n5".to_string(), "level_name".to_string(), DuplicateKey),
            ("n6".to_string(), "to".to_string(), DanglingReference),
            ("n8".to_string(), "building_set".to_string(), DanglingReference),
            ("n9".to_string(), "key".to_string(), MissingKey),
        ]
    );
    assert_eq!(issues[0].message, "ca1 already exists; this row replaces it rather than adding one.");
    assert_eq!(issues[1].message, "No chain named nochain.");
    assert_eq!(issues[3].message, "level_name is empty; it is what names this row.");
    assert_eq!(issues[4].message, "Same key as another new row; only the last one survives.");
}

#[test]
fn cai_rows_come_with_the_superchain() {
    let t = world(&[
        ("building_chains_tables", &[&[("key", "ca"), ("building_superchain", "sa")], &[("key", "cb")]]),
        ("cai_construction_system_building_values_tables", &[&[("building_chain", "ca"), ("v", "1")]]),
        ("cai_construction_system_synergies_tables", &[&[("existing_building_chain_key", "ca"), ("potential_buiding_chain_key", "cb"), ("synergy_policy_key", "p")]]),
    ]);
    let d = build(&t, &HashMap::new());
    let a = cai_rows(&d, "ca");
    assert_eq!(a.rows_by_table.0.iter().map(|(t, r)| (t.as_str(), r.len())).collect::<Vec<_>>(), [("cai_construction_system_building_values_tables", 1), ("cai_construction_system_synergies_tables", 1)]);
    assert_eq!(a.super_chain.as_deref(), Some("sa"));
    let b = cai_rows(&d, "cb");
    assert_eq!(b.rows_by_table.0.len(), 1);
    assert_eq!(b.super_chain.as_deref(), Some(""), "a chain without a superchain has an empty one");
    let none = cai_rows(&d, "unknown");
    assert!(none.rows_by_table.0.is_empty() && none.super_chain.is_none());
    assert_eq!(serde_json::to_string(&none).unwrap(), r#"{"rowsByTable":{}}"#);
}

/// Timing probe on real data: `WHMM_BLD_DATA=<dataJson file> cargo test --release -p whmm-features perf_probe -- --ignored --nocapture`.
#[test]
#[ignore]
fn perf_probe() {
    let Ok(path) = std::env::var("WHMM_BLD_DATA") else { return };
    let text = std::fs::read_to_string(path).unwrap();
    let t = std::time::Instant::now();
    let data: BuiltBuildingsData = serde_json::from_str(&text).unwrap();
    println!("parse data: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let types = resolve_foreign_slot_types(&data);
    println!("foreign slot types ({}): {:?}", types.len(), t.elapsed());
    let t = std::time::Instant::now();
    let catalog = build_catalog(&data, &[], &IconUrls { loaded: &HashSet::new(), generation: 1 });
    println!("catalog build: {:?}", t.elapsed());
    let t = std::time::Instant::now();
    let json = serde_json::to_string(&catalog).unwrap();
    println!("catalog serialise: {:?} ({} kB)", t.elapsed(), json.len() / 1024);
    let mut loaded: HashSet<String> = HashSet::new();
    for effects in data.effects_by_level.values() {
        for e in effects {
            if let Some(i) = &e.icon {
                loaded.insert(normalize_icon_path(&format!("ui\\campaign ui\\effect_bundles\\{i}")));
            }
        }
    }
    for units in data.garrison_by_level.values().chain(data.recruitable_by_level.values()) {
        for u in units {
            if let Some(c) = &u.card_path {
                loaded.insert(normalize_icon_path(c));
            }
        }
    }
    for region in ["wh3_main_chaos|wh3_main_chaos_region_castle_drachenfels", "wh3_main_combi|wh3_main_combi_region_blood_mountain"] {
        let (campaign, region) = region.split_once('|').unwrap();
        let q = query(campaign, region);
        let t = std::time::Instant::now();
        let mut view = resolve_region_buildings(&data, &q);
        println!("{region}: resolve {:?}", t.elapsed());
        let t = std::time::Instant::now();
        decorate_view(&mut view, &DecorateCtx { icons: IconUrls { loaded: &loaded, generation: 1 }, icon_path_by_base_name: &JsRecord::new(), clone_paths: None, db_pack_path: "" });
        println!("  decorate {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let json = serde_json::to_string(&view).unwrap();
        println!("  serialise {:?} ({} kB)", t.elapsed(), json.len() / 1024);
    }
    let mut q = query("main", "");
    q.mode = Some(BuildingsBoardMode::Horde);
    let t = std::time::Instant::now();
    let _ = resolve_cultures_without_chains(&data, &q);
    println!("cultures without chains: {:?}", t.elapsed());
}

// ---------------------------------------------------------------------------------------------------------------
// Landmarks

/// Campaign `main`: r1 (slots t1 and port), r2 (t2). Campaign `other`: two regions that share `generic`.
/// `own` and `port` are only in r1, `culture_b` only in r2, `everywhere` in r1 and r2, `generic` once in `main` but twice
/// in `other`, `gone` is removed again by its template.
fn landmark_world() -> Vec<Vec<Chunk>> {
    let chains = ["own", "port", "culture_b", "everywhere", "generic", "gone"];
    let chain_rows: Vec<Vec<(&str, &str)>> = chains.iter().map(|c| vec![("key", *c)]).collect();
    let chain_rows: Vec<RowSpec> = chain_rows.iter().map(Vec::as_slice).collect();
    let mut tables = world(&[
        (
            "building_levels_tables",
            &[
                &[("level_name", "own2"), ("chain", "own"), ("level", "2")],
                &[("level_name", "own1"), ("chain", "own"), ("level", "1")],
                &[("level_name", "port1"), ("chain", "port"), ("level", "1")],
                &[("level_name", "b1"), ("chain", "culture_b"), ("level", "1")],
                &[("level_name", "e1"), ("chain", "everywhere"), ("level", "1")],
                &[("level_name", "g1"), ("chain", "generic"), ("level", "1")],
                &[("level_name", "x1"), ("chain", "gone"), ("level", "1")],
            ],
        ),
        (
            "building_culture_variants_tables",
            &[
                &[("building", "own1"), ("culture", "emp")],
                &[("building", "own2"), ("culture", "emp")],
                &[("building", "port1"), ("culture", "")],
                &[("building", "b1"), ("culture", "chs")],
                &[("building", "e1"), ("culture", "")],
                &[("building", "g1"), ("culture", "")],
                &[("building", "x1"), ("culture", "")],
            ],
        ),
        ("building_sets_tables", &[&[("key", "s"), ("sort_order", "1")], &[("key", "s_more"), ("sort_order", "2")]]),
        (
            "building_set_to_building_junctions_tables",
            &[
                &[("building_chain", "own"), ("building_set", "s")],
                &[("building_chain", "own"), ("building_set", "s_more")],
                &[("building_chain", "port"), ("building_set", "s")],
                &[("building_chain", "culture_b"), ("building_set", "s")],
                &[("building_chain", "everywhere"), ("building_set", "s")],
                &[("building_chain", "generic"), ("building_set", "s")],
                &[("building_chain", "gone"), ("building_set", "s")],
            ],
        ),
        (
            "slot_template_permitted_building_chains_tables",
            &[
                &[("slot_template", "t1"), ("chain", "own")],
                &[("slot_template", "t1"), ("chain", "everywhere")],
                &[("slot_template", "t1"), ("chain", "generic")],
                &[("slot_template", "t1"), ("chain", "gone")],
                &[("slot_template", "t1"), ("chain", "gone"), ("remove", "true")],
                &[("slot_template", "port"), ("chain", "port")],
                &[("slot_template", "t2"), ("chain", "everywhere")],
                &[("slot_template", "t2"), ("chain", "culture_b")],
                &[("slot_template", "g"), ("chain", "generic")],
            ],
        ),
        (
            "start_pos_region_slot_templates_tables",
            &[
                &[("campaign", "main"), ("region", "r1"), ("slot_template", "t1"), ("slot_type", "secondary")],
                &[("campaign", "main"), ("region", "r1"), ("slot_template", "port"), ("slot_type", "port")],
                &[("campaign", "main"), ("region", "r2"), ("slot_template", "t2"), ("slot_type", "secondary")],
                &[("campaign", "other"), ("region", "a"), ("slot_template", "g"), ("slot_type", "secondary")],
                &[("campaign", "other"), ("region", "b"), ("slot_template", "g"), ("slot_type", "secondary")],
            ],
        ),
        ("cultures_tables", &[&[("key", "emp")], &[("key", "chs")]]),
        ("cultures_subcultures_tables", &[&[("subculture", "sub_emp"), ("culture", "emp")], &[("subculture", "sub_chs"), ("culture", "chs")]]),
        ("factions_tables", &[&[("key", "f_emp"), ("subculture", "sub_emp")], &[("key", "f_chs"), ("subculture", "sub_chs")]]),
    ]);
    let chain_tables = world(&[("building_chains_tables", &chain_rows)]);
    let at = table_index("building_chains_tables").unwrap();
    tables[at] = chain_tables[at].clone();
    tables
}

fn landmarks(query: BuildingsLandmarksQuery) -> Vec<(String, Vec<String>)> {
    let data = build(&landmark_world(), &HashMap::new());
    let index = LandmarkIndex::build(&data);
    resolve_landmarks(&data, &index, &query)
        .into_iter()
        .map(|r| (r.region, r.tiles.into_iter().map(|t| t.level_key).collect()))
        .collect()
}

fn landmarks_query(campaign: &str) -> BuildingsLandmarksQuery {
    BuildingsLandmarksQuery { campaign: campaign.into(), include_settlements_and_ports: true, ..Default::default() }
}

fn expected(rows: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    rows.iter().map(|(region, keys)| (region.to_string(), keys.iter().map(|k| k.to_string()).collect())).collect()
}

#[test]
fn landmarks_are_the_chains_of_one_region_and_of_no_shared_campaign() {
    // `everywhere` is in two regions, `generic` in two of another campaign, `gone` is removed. `own` is bound to two
    // sets: its levels appear once, ascending.
    assert_eq!(landmarks(landmarks_query("main")), expected(&[("r1", &["own1", "own2", "port1"]), ("r2", &["b1"])]));
    assert_eq!(landmarks(landmarks_query("other")), expected(&[]));
    assert_eq!(landmarks(landmarks_query("missing")), expected(&[]));
}

#[test]
fn landmarks_follow_the_culture_subculture_and_faction_filters() {
    let empire = expected(&[("r1", &["own1", "own2", "port1"])]);
    let chaos = expected(&[("r1", &["port1"]), ("r2", &["b1"])]);
    for (culture, subculture, faction, want) in [
        (Some("emp"), None, None, &empire),
        (None, Some("sub_emp"), None, &empire),
        (None, None, Some("f_emp"), &empire),
        (Some("chs"), None, None, &chaos),
        (None, Some("sub_chs"), None, &chaos),
        (None, None, Some("f_chs"), &chaos),
    ] {
        let query = BuildingsLandmarksQuery {
            culture: culture.map(str::to_string),
            subculture: subculture.map(str::to_string),
            faction: faction.map(str::to_string),
            ..landmarks_query("main")
        };
        assert_eq!(&landmarks(query.clone()), want, "{query:?}");
    }
}

#[test]
fn landmarks_can_leave_out_settlement_and_port_chains() {
    let query = BuildingsLandmarksQuery { include_settlements_and_ports: false, ..landmarks_query("main") };
    assert_eq!(landmarks(query), expected(&[("r1", &["own1", "own2"]), ("r2", &["b1"])]));
}

#[test]
fn landmark_versions_name_who_gets_them() {
    let mut tables = landmark_world();
    let extra = world(&[
        (
            "factions_tables",
            &[
                &[("key", "f_emp"), ("subculture", "sub_emp")],
                &[("key", "f_emp2"), ("subculture", "sub_emp")],
                &[("key", "f_emp3"), ("subculture", "sub_emp")],
                &[("key", "f_chs"), ("subculture", "sub_chs")],
            ],
        ),
        (
            "building_culture_variants_tables",
            &[
                &[("building", "own1"), ("culture", "emp")],
                &[("building", "own2"), ("culture", "emp")],
                &[("building", "own2"), ("culture", ""), ("faction", "f_emp2")],
                &[("building", "port1"), ("culture", "")],
                &[("building", "port1"), ("culture", ""), ("subculture", "sub_without_factions")],
                &[("building", "b1"), ("culture", ""), ("subculture", "sub_without_factions")],
            ],
        ),
    ]);
    for table in ["factions_tables", "building_culture_variants_tables"] {
        let at = table_index(table).unwrap();
        tables[at] = extra[at].clone();
    }
    let data = build(&tables, &HashMap::new());
    let regions = resolve_landmarks(&data, &LandmarkIndex::build(&data), &landmarks_query("main"));
    let versions = |regions: &[BuildingsLandmarkRegion], level: &str| {
        let level = regions.iter().find_map(|r| r.levels.get(level)).unwrap().clone();
        let who = |a: &LandmarkAudience| if a.is_everyone { "everyone".to_string() } else { a.entries.iter().map(|e| format!("{:?} {}", e.kind, e.key)).collect::<Vec<_>>().join(", ") };
        (level.versions.iter().map(|v| who(&v.audience)).collect::<Vec<_>>(), level.has_other_versions)
    };
    let want = |names: &[&str], others: bool| (names.iter().map(|n| n.to_string()).collect::<Vec<_>>(), others);
    // the open filter picks the variant of the subculture without factions, so the one everybody gets is shown
    assert_eq!(versions(&regions, "port1"), want(&["everyone"], false));
    let port = regions[0].tiles.iter().find(|t| t.level_key == "port1").unwrap();
    assert_eq!(port.variant.as_ref().unwrap().subculture, "");
    assert_eq!(versions(&regions, "own1"), want(&["Culture emp"], false));
    // the version most factions get comes first, and is the tile's
    assert_eq!(versions(&regions, "own2"), want(&["Faction f_emp, Faction f_emp3", "Faction f_emp2"], false));
    let own = regions[0].tiles.iter().find(|t| t.level_key == "own2").unwrap();
    assert_eq!(own.variant.as_ref().unwrap().culture, "emp");
    // nobody can build it
    assert_eq!(versions(&regions, "b1"), want(&[""], false));

    // only versions the filter's factions get, and whether there are others
    let query = BuildingsLandmarksQuery { faction: Some("f_emp2".into()), ..landmarks_query("main") };
    let regions = resolve_landmarks(&data, &LandmarkIndex::build(&data), &query);
    assert_eq!(versions(&regions, "own2"), want(&["Faction f_emp2"], true));
}

/// The landmark world with these availability rows for `own` and only these culture variants. `f_emp` and `f_emp2` share
/// `sub_emp`.
fn own_data(availabilities: &[RowSpec], variants: &[RowSpec]) -> BuiltBuildingsData {
    let mut tables = landmark_world();
    let variants: Vec<RowSpec> = variants.to_vec();
    let extra = world(&[
        ("factions_tables", &[&[("key", "f_emp"), ("subculture", "sub_emp")], &[("key", "f_emp2"), ("subculture", "sub_emp")]]),
        ("building_culture_variants_tables", &variants),
        ("building_chain_availability_sets_tables", &[&[("building_chain", "own"), ("id", "1")]]),
        ("building_chain_availabilities_tables", availabilities),
    ]);
    for table in ["factions_tables", "building_culture_variants_tables", "building_chain_availability_sets_tables", "building_chain_availabilities_tables"] {
        let at = table_index(table).unwrap();
        tables[at] = extra[at].clone();
    }
    build(&tables, &HashMap::new())
}

/// Whether `own1` is specific to what is picked.
fn own_is_specific(availabilities: &[RowSpec], variants: &[RowSpec], subculture: Option<&str>, faction: Option<&str>) -> bool {
    let data = own_data(availabilities, variants);
    let query = BuildingsLandmarksQuery {
        culture: (subculture.is_none() && faction.is_none()).then(|| "emp".to_string()),
        subculture: subculture.map(str::to_string),
        faction: faction.map(str::to_string),
        ..landmarks_query("main")
    };
    let regions = resolve_landmarks(&data, &LandmarkIndex::build(&data), &query);
    regions.iter().find_map(|r| r.levels.get("own1")).expect("own1 is listed").is_specific
}

#[test]
fn landmarks_are_specific_to_the_narrowest_of_availability_and_variant() {
    const PLAIN: &[RowSpec] = &[&[("building", "own1"), ("culture", "emp")]];
    const FACTION_ROW: &[(&str, &str)] = &[("id", "1"), ("set_id", "1"), ("culture", "emp"), ("sub_culture", "sub_emp"), ("faction", "f_emp")];
    const SUBCULTURE_ROW: &[(&str, &str)] = &[("id", "2"), ("set_id", "1"), ("culture", "emp"), ("sub_culture", "sub_emp")];
    const CULTURE_ROW: &[(&str, &str)] = &[("id", "3"), ("set_id", "1"), ("culture", "emp")];
    let faction = |rows: &[RowSpec], variants: &[RowSpec]| own_is_specific(rows, variants, None, Some("f_emp"));
    let subculture = |rows: &[RowSpec], variants: &[RowSpec]| own_is_specific(rows, variants, Some("sub_emp"), None);

    // a faction's own availability row
    assert!(faction(&[FACTION_ROW], PLAIN));
    assert!(!subculture(&[FACTION_ROW], PLAIN));
    // the faction is only repeated beside its whole subculture
    assert!(!faction(&[FACTION_ROW, SUBCULTURE_ROW], PLAIN));
    assert!(subculture(&[FACTION_ROW, SUBCULTURE_ROW], PLAIN));
    // the whole culture is not specific to the subculture
    assert!(!subculture(&[CULTURE_ROW], PLAIN));
    // only one faction has a variant
    const FACTION_VARIANT: &[RowSpec] = &[&[("building", "own1"), ("culture", "emp"), ("faction", "f_emp")]];
    assert!(faction(&[CULTURE_ROW], FACTION_VARIANT));
    assert!(!subculture(&[CULTURE_ROW], FACTION_VARIANT));
    // a faction's own version of a building its culture gets too
    const RESKIN: &[RowSpec] = &[&[("building", "own1"), ("culture", "emp")], &[("building", "own1"), ("culture", "emp"), ("faction", "f_emp")]];
    assert!(!faction(&[CULTURE_ROW], RESKIN));
    // nothing, or only a culture, picked
    assert!(!own_is_specific(&[FACTION_ROW], PLAIN, None, None));
}

#[test]
fn landmarks_are_counted_for_exactly_what_they_need() {
    const PLAIN: &[RowSpec] = &[&[("building", "own1"), ("culture", "emp")], &[("building", "own2"), ("culture", "emp")]];
    const FACTION_ROW: &[(&str, &str)] = &[("id", "1"), ("set_id", "1"), ("culture", "emp"), ("sub_culture", "sub_emp"), ("faction", "f_emp")];
    const SUBCULTURE_ROW: &[(&str, &str)] = &[("id", "2"), ("set_id", "1"), ("culture", "emp"), ("sub_culture", "sub_emp")];
    const CULTURE_ROW: &[(&str, &str)] = &[("id", "3"), ("set_id", "1"), ("culture", "emp")];
    // named by a row, but the variants keep every faction but `emp`'s out
    const OTHER_ROW: &[(&str, &str)] = &[("id", "4"), ("set_id", "1"), ("culture", "chs")];
    // each with its own landmarks, then all it gets
    let count = |data: &BuiltBuildingsData, include_settlements_and_ports: bool| {
        assert_counts_follow_the_filters(data, "main", include_settlements_and_ports);
        let counts = count_landmarks(data, &LandmarkIndex::build(data), "main", include_settlements_and_ports);
        let of = |by_key: &std::collections::BTreeMap<String, LandmarkCount>, key: &str| (by_key[key].own, by_key[key].total);
        [of(&counts.cultures, "emp"), of(&counts.subcultures, "sub_emp"), of(&counts.factions, "f_emp"), of(&counts.factions, "f_emp2")]
    };
    // both levels need it, and the chain counts once
    assert_eq!(count(&own_data(&[FACTION_ROW], PLAIN), true), [(0, 1), (0, 1), (1, 1), (0, 0)]);
    assert_eq!(count(&own_data(&[FACTION_ROW, SUBCULTURE_ROW], PLAIN), true), [(0, 1), (1, 1), (0, 1), (0, 1)]);
    assert_eq!(count(&own_data(&[FACTION_ROW, SUBCULTURE_ROW, CULTURE_ROW, OTHER_ROW], PLAIN), true), [(1, 1), (0, 1), (0, 1), (0, 1)]);
    // the port is the culture's too
    const WITH_PORT: &[RowSpec] = &[&[("building", "own1"), ("culture", "emp")], &[("building", "port1"), ("culture", "emp")]];
    let data = own_data(&[CULTURE_ROW], WITH_PORT);
    assert_eq!(count(&data, true), [(2, 2), (0, 2), (0, 2), (0, 2)]);
    assert_eq!(count(&data, false), [(1, 1), (0, 1), (0, 1), (0, 1)]);
    // the map's default world, where a chain needs no availability
    assert_counts_follow_the_filters(&build(&landmark_world(), &HashMap::new()), "main", true);
}

/// Every count is what the map would show, and call specific, with that value picked.
fn assert_counts_follow_the_filters(data: &BuiltBuildingsData, campaign: &str, include_settlements_and_ports: bool) {
    let index = LandmarkIndex::build(data);
    let counts = count_landmarks(data, &index, campaign, include_settlements_and_ports);
    let shown = |culture: Option<&String>, subculture: Option<&String>, faction: Option<&String>| {
        let query = BuildingsLandmarksQuery {
            culture: culture.cloned(),
            subculture: subculture.cloned(),
            faction: faction.cloned(),
            include_settlements_and_ports,
            ..landmarks_query(campaign)
        };
        let regions = resolve_landmarks(data, &index, &query);
        let chains = |only_specific: bool| {
            let tiles = regions.iter().flat_map(|r| r.tiles.iter().map(move |t| (r, t)));
            tiles.filter(|(r, t)| !only_specific || r.levels.get(&t.level_key).unwrap().is_specific).map(|(_, t)| &t.chain_key).collect::<HashSet<_>>().len()
                as u32
        };
        LandmarkCount { own: chains(true), total: chains(false) }
    };
    // nothing is called specific to a culture
    counts.cultures.par_iter().for_each(|(key, count)| assert_eq!(count.total, shown(Some(key), None, None).total, "culture {key}"));
    counts.subcultures.par_iter().for_each(|(key, count)| assert_eq!(*count, shown(None, Some(key), None), "subculture {key}"));
    counts.factions.par_iter().for_each(|(key, count)| assert_eq!(*count, shown(None, None, Some(key)), "faction {key}"));
}

/// The counts on real data, against the map's own answers: like `perf_probe`, with `landmark_counts_probe`.
#[test]
#[ignore]
fn landmark_counts_probe() {
    let Ok(path) = std::env::var("WHMM_BLD_DATA") else { return };
    let data: BuiltBuildingsData = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let index = LandmarkIndex::build(&data);
    let t = std::time::Instant::now();
    let regions = resolve_landmarks(&data, &index, &landmarks_query("wh3_main_combi"));
    println!("open filter: {} regions, {:?}", regions.len(), t.elapsed());
    let t = std::time::Instant::now();
    let counts = count_landmarks(&data, &index, "wh3_main_combi", true);
    println!("counts for {} factions: {:?}", counts.factions.len(), t.elapsed());
    println!("{:?}", counts.cultures);
    let t = std::time::Instant::now();
    assert_counts_follow_the_filters(&data, "wh3_main_combi", true);
    println!("all equal, {:?}", t.elapsed());
}
