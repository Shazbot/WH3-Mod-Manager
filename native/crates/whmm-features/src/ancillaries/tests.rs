use super::assemble::*;
use super::cache;
use super::extract::*;
use super::model_cache::{self, IconBytes};
use super::pending::*;
use super::view::*;
use crate::cache::PackIdentity;
use crate::icons::IconLoad;
use crate::skills::cache::CoreKey;
use crate::skills::JsObject;
use crate::unit_viewer::extract::Chunk;
use std::collections::{HashMap, HashSet};

fn chunk(cols: &[&str], rows: &[&[&str]], origin: Option<&str>) -> Chunk {
    Chunk {
        cols: cols.iter().map(|c| c.to_string()).collect(),
        data: (0..cols.len()).map(|c| rows.iter().map(|r| r[c].to_string()).collect()).collect(),
        rows: rows.len(),
        origin: origin.map(str::to_string),
    }
}

fn add(source: &mut Source, table: &str, cols: &[&str], rows: &[&[&str]], origin: Option<&str>) {
    source.tables[table_index(table).unwrap()].push(chunk(cols, rows, origin));
}

/// Vanilla: two categories, a subcategory, two groupings, two types, three effects, three ancillaries.
fn vanilla() -> Source {
    let mut s = Source::default();
    add(&mut s, "ancillaries_categories_tables", &["category", "icon_name", "sort_order"], &[&["b_cat", "icon_b", "2"], &["a_cat", "", "1"]], None);
    add(&mut s, "ancillaries_subcategories_tables", &["subcategory"], &[&["sub_z"], &["sub_a"]], None);
    add(
        &mut s,
        "ancillary_uniqueness_groupings_tables",
        &["group_key", "uniqueness_min", "uniqueness_max", "col_r", "col_g", "col_b", "ui_state"],
        &[&["rare", "50", "100", "300", "-4", "12.5", "st"], &["common", "0", "49", "1", "2", "3", ""]],
        None,
    );
    add(&mut s, "ancillary_types_tables", &["type", "ui_icon"], &[&["t_sword", "ui/Campaign UI/Ancillaries/Sword.png"], &["t_none", ""], &["t_a", "ui\\campaign ui\\ancillaries\\a.png"]], None);
    add(
        &mut s,
        "effects_tables",
        &["effect", "icon", "is_positive_value_good"],
        &[&["eff_speed", "speed.png", "true"], &["eff_bad", "bad.png", "false"], &["eff_unused", "", ""]],
        None,
    );
    add(
        &mut s,
        "ancillary_to_effects_tables",
        &["ancillary", "effect", "effect_scope", "value"],
        &[
            &["anc_1", "eff_speed", "scope_b", "5"],
            &["anc_1", "eff_bad", "scope_a", "-3"],
            &["anc_2", "eff_speed", "scope_b", "2"],
            &["anc_3", "eff_speed", "scope_a", "x"],
            &["anc_3", "eff_speed", "scope_a", "1"],
            &["anc_3", "eff_missing", "", "1"],
        ],
        None,
    );
    add(
        &mut s,
        "ancillaries_tables",
        &["key", "category", "subcategory", "type", "uniqueness_score", "extra"],
        &[
            &["anc_1", "b_cat", "sub_z", "t_sword", "60", "x1"],
            &["anc_2", "a_cat", "", "t_none", "10", "x2"],
            &["anc_3", "a_cat", "sub_a", "t_a", "70", "x3"],
        ],
        None,
    );
    add(&mut s, "ancillary_info_tables", &["ancillary"], &[&["anc_1"], &["anc_2"]], None);
    s
}

fn loc_map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn vanilla_loc() -> HashMap<String, String> {
    loc_map(&[
        ("ancillaries_onscreen_name_anc_1", "Zed Sword"),
        ("ancillaries_onscreen_name_anc_2", "Alpha [[img:x]][[/img]]Ring"),
        ("ancillaries_onscreen_name_anc_3", "{{tr:tr_name}}"),
        ("ui_text_replacements_localised_text_tr_name", "Nested {{tr:inner}}"),
        ("ancillaries_explanation_text_anc_1", "Explained"),
        ("ancillaries_colour_text_anc_1", "Coloured"),
        ("ancillaries_categories_onscreen_name_a_cat", "Ay"),
        ("ancillaries_categories_onscreen_name_b_cat", "Bee"),
        ("ancillaries_subcategories_onscreen_name_sub_z", "Zeta"),
        ("ancillary_uniqueness_groupings_onscreen_name_rare", "Rare"),
        ("ancillary_uniqueness_groupings_description_rare", "[[img:y]][[/img]]"),
        ("effects_description_eff_speed", "Speed %+n%"),
        ("effects_description_eff_bad", "Bad %n"),
        ("effects_description_eff_unused", "Unused effect"),
    ])
}

fn tables(m: &Merged) -> Tables<'_> {
    tables_of(&m.tables)
}

fn build_merged(m: &Merged) -> AncillariesData {
    let get = |k: &str| m.localizations.get(k).cloned();
    build_data(&tables(m), &get, &m.origins)
}

fn base() -> (Merged, AncillariesData) {
    let mut v = vanilla();
    v.localizations = vanilla_loc().into_iter().collect();
    let m = merge(v, Vec::new());
    let d = build_merged(&m);
    (m, d)
}

#[test]
fn builds_sorted_catalog_data() {
    let (_, d) = base();
    // categories by sort order, names fall back to the key
    let cats: Vec<(&str, &str)> = d.categories.iter().map(|c| (c.key.as_str(), c.localized_name.as_str())).collect();
    assert_eq!(cats, [("a_cat", "Ay"), ("b_cat", "Bee")]);
    assert_eq!(d.categories[0].icon_name, None);
    assert_eq!(d.categories[1].icon_name.as_deref(), Some("icon_b"));
    // subcategories by name: "Zeta" vs the key "sub_a"
    let subs: Vec<&str> = d.subcategories.iter().map(|c| c.localized_name.as_str()).collect();
    assert_eq!(subs, ["sub_a", "Zeta"]);
    // groupings by range; colours rounded and clamped; a description that is only an image is undefined
    let groups: Vec<(&str, f64, f64, f64, f64)> =
        d.uniqueness_groupings.iter().map(|g| (g.group_key.as_str(), g.uniqueness_min.0, g.color.r.0, g.color.g.0, g.color.b.0)).collect();
    assert_eq!(groups, [("common", 0.0, 1.0, 2.0, 3.0), ("rare", 50.0, 255.0, 0.0, 13.0)]);
    assert_eq!(d.uniqueness_groupings[1].description, None);
    assert_eq!(d.uniqueness_groupings[1].ui_state.as_deref(), Some("st"));
    assert_eq!(d.uniqueness_groupings[0].ui_state, None);
    // types: sorted by UTF-16 order, icons normalised, a type without an icon has none
    assert_eq!(d.type_keys, ["t_a", "t_none", "t_sword"]);
    let icons: Vec<(&str, &str)> = d.type_icons.0.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(icons, [("t_sword", "ui\\Campaign UI\\Ancillaries\\Sword.png"), ("t_a", "ui\\campaign ui\\ancillaries\\a.png")]);
    // ancillaries: category order, then subcategory, then name; names localised, image tags stripped, {{tr:}} resolved
    let order: Vec<(&str, &str)> = d.ancillaries.iter().map(|a| (a.key.as_str(), a.localized_name.as_str())).collect();
    assert_eq!(order, [("anc_2", "Alpha Ring"), ("anc_3", "Nested {{tr:inner}}"), ("anc_1", "Zed Sword")]);
    let anc3 = &d.ancillaries[1];
    assert_eq!(anc3.icon_path.as_deref(), Some("ui\\campaign ui\\ancillaries\\a.png"));
    assert_eq!(anc3.uniqueness_grouping.as_ref().unwrap().group_key, "rare");
    assert_eq!(d.ancillaries[0].icon_path, None);
    assert_eq!(d.ancillaries[0].uniqueness_grouping.as_ref().unwrap().group_key, "common");
    assert_eq!(d.row_values_by_key["anc_1"].0.iter().find(|(c, _)| c == "extra").unwrap().1, "x1");
    assert_eq!(d.info_keys, ["anc_1", "anc_2"]);
}

#[test]
fn effects_scopes_and_effect_rows() {
    let (_, d) = base();
    // the (ancillary, effect) pair keeps the first position and the last row: x -> 0 then 1 replaced the first
    let rows = &d.effects_by_ancillary["anc_3"];
    let got: Vec<(&str, f64, &str)> = rows.iter().map(|r| (r.effect_key.as_str(), r.value.0, r.localized_key.as_str())).collect();
    assert_eq!(got, [("eff_missing", 1.0, "eff_missing"), ("eff_speed", 1.0, "Speed +1%")]);
    // `%+n%`: the `%n%` replacement does not match, `%n` does; "%+n" is the third pattern, so see the text
    let anc1 = &d.effects_by_ancillary["anc_1"];
    let keys: Vec<&str> = anc1.iter().map(|r| r.localized_key.as_str()).collect();
    assert_eq!(keys, ["Bad -3", "Speed +5%"]);
    assert!(!anc1[0].is_positive_value_good);
    assert_eq!(anc1[1].icon.as_deref(), Some("speed.png"));
    assert_eq!(d.effect_scopes, ["scope_a", "scope_b"]);
    // every effect of effects_tables, used ones flagged, sorted by name
    let opts: Vec<(&str, &str, bool, Option<&str>)> = d
        .effects
        .iter()
        .map(|e| (e.key.as_str(), e.localized_name.as_str(), e.used_by_ancillaries, e.preferred_scope.as_deref()))
        .collect();
    assert_eq!(
        opts,
        [
            ("eff_bad", "Bad %n", true, Some("scope_a")),
            ("eff_speed", "Speed %+n%", true, Some("scope_b")),
            ("eff_unused", "Unused effect", false, None),
        ]
    );
}

#[test]
fn rows_merge_with_the_last_winning_and_origins() {
    let mut v = vanilla();
    v.localizations = vanilla_loc().into_iter().collect();
    let mut a = Source::default();
    add(&mut a, "ancillaries_tables", &["key", "category", "type", "uniqueness_score"], &[&["anc_1", "a_cat", "t_a", "5"], &[" new_a ", "a_cat", "t_a", "5"]], Some("mods\\a.pack"));
    let mut b = Source::default();
    add(&mut b, "ancillaries_tables", &["key", "category", "type", "uniqueness_score"], &[&["anc_1", "a_cat", "t_sword", "5"]], Some("mods\\b.pack"));
    add(&mut b, "effects_tables", &["effect", "icon"], &[&["eff_speed", "other.png"]], Some("mods\\b.pack"));
    // the list order is the priority: b is listed last, so b wins anc_1; vanilla rows keep their position
    let m = merge(v, vec![a, b]);
    let d = build_merged(&m);
    let anc1 = d.ancillaries.iter().find(|x| x.key == "anc_1").unwrap();
    assert_eq!(anc1.type_, "t_sword");
    assert_eq!(anc1.origin_pack_path.as_deref(), Some("mods\\b.pack"));
    assert_eq!(anc1.subcategory, "", "the whole row is replaced");
    let new_a = d.ancillaries.iter().find(|x| x.key == "new_a").unwrap();
    assert_eq!(new_a.origin_pack_path.as_deref(), Some("mods\\a.pack"), "keys are trimmed for the origin");
    assert_eq!(d.ancillaries.iter().find(|x| x.key == "anc_2").unwrap().origin_pack_path, None);
    // the effect icon column of the later row; its is_positive_value_good column is gone: defaults to true
    assert_eq!(d.effects.iter().find(|e| e.key == "eff_speed").unwrap().icon.as_deref(), Some("other.png"));
    assert_eq!(d.effects_by_ancillary["anc_1"].iter().find(|r| r.effect_key == "eff_speed").unwrap().icon.as_deref(), Some("other.png"));
}

#[test]
fn loc_capture_and_priority() {
    // a mod with a row for anc_1 and an empty name for it, one translation-only text, and a non-prefix key
    let mut m1 = Source::default();
    add(&mut m1, "ancillaries_tables", &["key", "category", "type"], &[&["anc_1", "a_cat", "t_a"]], Some("mods\\m1.pack"));
    let own = loc_map(&[
        ("ancillaries_onscreen_name_anc_1", ""),
        ("ancillaries_onscreen_name_anc_2", "Translated"),
        ("ancillaries_explanation_text_anc_1", "Mod explanation"),
        ("unrelated_key", "ignored"),
    ]);
    let get = |k: &str| own.get(k).cloned();
    // `getEntries()` drops the empty text, `get` returns it
    let entries: Vec<(String, String)> = own.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect();
    m1.capture(&get, Some(&entries));
    // the row's own keys are recorded with get (the empty text included), the whole loc table by prefix (no empties)
    assert_eq!(m1.localizations.get("ancillaries_onscreen_name_anc_1").map(String::as_str), Some(""));
    assert_eq!(m1.localizations.get("ancillaries_onscreen_name_anc_2").map(String::as_str), Some("Translated"));
    assert_eq!(m1.localizations.get("ancillaries_explanation_text_anc_1").map(String::as_str), Some("Mod explanation"));
    assert!(!m1.localizations.contains_key("unrelated_key"));
    assert!(!m1.localizations.contains_key("ancillaries_colour_text_anc_1"), "keys the mod does not define are not recorded");

    // a second mod with only an empty text and no rows: nothing is recorded (the table scan drops the empty text)
    let mut m2 = Source::default();
    let own2 = loc_map(&[("ancillaries_onscreen_name_anc_2", "")]);
    m2.capture(&|k| own2.get(k).cloned(), Some(&[]));
    assert!(m2.localizations.is_empty());

    let mut v = vanilla();
    v.localizations = vanilla_loc().into_iter().collect();
    let merged = merge(v, vec![m1, m2]);
    // the mod's empty text shadows the vanilla one (the key falls back); the translation wins; vanilla stays elsewhere
    assert_eq!(merged.localizations["ancillaries_onscreen_name_anc_1"], "");
    let d = build_merged(&merged);
    let name = |k: &str| d.ancillaries.iter().find(|a| a.key == k).unwrap().localized_name.clone();
    assert_eq!(name("anc_1"), "anc_1");
    assert_eq!(name("anc_2"), "Translated");
    assert_eq!(name("anc_3"), "Nested {{tr:inner}}");
}

#[test]
fn replacement_tokens_are_recorded_with_one_level_of_nesting() {
    let mut s = Source::default();
    add(&mut s, "ancillaries_tables", &["key"], &[&["k"]], None);
    let own = loc_map(&[
        ("ancillaries_onscreen_name_k", "{{tr:a}} and {{tr:b}} {{TR:}}"),
        ("ui_text_replacements_localised_text_a", "{{tr:deep}}"),
        ("ui_text_replacements_localised_text_deep", "Deep"),
        ("b", "plain b"),
        ("ui_text_replacements_localised_text_b", ""),
    ]);
    s.capture(&|k| own.get(k).cloned(), None);
    let keys: Vec<&str> = s.localizations.keys().map(String::as_str).collect();
    // `b`: the empty replacement text counts as found (`??`), so `b` itself is not recorded
    assert_eq!(keys, ["ancillaries_onscreen_name_k", "ui_text_replacements_localised_text_a", "ui_text_replacements_localised_text_b", "ui_text_replacements_localised_text_deep"]);
}

fn pending(rows: &[(&str, &[(&str, &str, &[(&str, &str)], Option<&str>)])]) -> AncillariesPendingRows {
    JsObject(
        rows.iter()
            .map(|(table, rs)| {
                (
                    table.to_string(),
                    rs.iter()
                        .map(|(id, _, values, origin)| AncillariesPendingRow {
                            id: id.to_string(),
                            values: JsObject(values.iter().map(|(c, v)| (c.to_string(), v.to_string())).collect()),
                            origin: origin.map(str::to_string),
                        })
                        .collect(),
                )
            })
            .collect(),
    )
}

fn apply(m: &Merged, p: &AncillariesPendingRows) -> Option<AncillariesData> {
    apply_pending(&tables(m), &m.localizations, &m.origins, p)
}

#[test]
fn pending_rows_add_override_and_leave_the_base_alone() {
    let (m, base) = base();
    let before = serde_json::to_value(&base).unwrap();
    assert!(apply(&m, &JsObject(Vec::new())).is_none(), "no rows: the base data applies");
    let p = pending(&[
        (
            "ancillaries_tables",
            &[
                ("r1", "", &[("key", "anc_new"), ("category", "a_cat"), ("type", "t_a"), ("uniqueness_score", "55")], Some("newAncillary")),
                ("r2", "", &[("key", "anc_1"), ("category", "b_cat"), ("type", "t_a")], Some("editAncillary")),
            ],
        ),
        (
            "ancillary_to_effects_tables",
            &[("r3", "", &[("ancillary", "anc_new"), ("effect", "eff_speed"), ("effect_scope", "scope_a"), ("value", "7")], None)],
        ),
        ("__loc__", &[("r4", "", &[("key", " ancillaries_onscreen_name_anc_new "), ("text", "Brand New")], None), ("r5", "", &[("key", "ancillaries_onscreen_name_anc_1"), ("text", "")], None)]),
    ]);
    let d = apply(&m, &p).unwrap();
    let new = d.ancillaries.iter().find(|a| a.key == "anc_new").unwrap();
    assert_eq!(new.localized_name, "Brand New", "the pending loc text, its key trimmed");
    assert_eq!(new.uniqueness_grouping.as_ref().unwrap().group_key, "rare");
    // an edit replaces the whole row, so only the given fields remain; an empty pending text shadows the base one
    let anc1 = d.ancillaries.iter().find(|a| a.key == "anc_1").unwrap();
    assert_eq!(anc1.localized_name, "anc_1");
    assert_eq!(anc1.type_, "t_a");
    let values: Vec<&str> = d.row_values_by_key["anc_1"].0.iter().map(|(c, _)| c.as_str()).collect();
    assert_eq!(values, ["key", "category", "type"]);
    assert_eq!(d.effects_by_ancillary["anc_new"][0].localized_key, "Speed +7%");
    // pending effect rows are marked, by the pair
    let marked = mark_pending_effects(&d.effects_by_ancillary["anc_new"], Some(&p));
    assert_eq!((marked[0].is_pending, marked[0].pending_row_id.as_deref()), (Some(true), Some("r3")));
    let unmarked = mark_pending_effects(&d.effects_by_ancillary["anc_1"], Some(&p));
    assert!(unmarked.iter().all(|e| e.is_pending.is_none()));
    assert!(mark_pending_effects(&d.effects_by_ancillary["anc_new"], None)[0].is_pending.is_none());
    // the base was not touched
    assert_eq!(serde_json::to_value(&base).unwrap(), before);
    assert!(m.tables[0].iter().all(|c| c.rows <= 3));
    // loc rows alone still rebuild
    let loc_only = pending(&[("__loc__", &[("l", "", &[("key", "ancillaries_onscreen_name_anc_2"), ("text", "Renamed")], None)])]);
    let d = apply(&m, &loc_only).unwrap();
    assert!(d.ancillaries.iter().any(|a| a.localized_name == "Renamed"));
}

#[test]
fn detail_and_catalog_use_the_base_texts_and_loaded_icons() {
    let (m, base) = base();
    let loaded: HashSet<String> = ["ui\\campaign ui\\ancillaries\\a.png", "ui\\campaign ui\\effect_bundles\\speed.png", "ui\\skins\\default\\icon_b.png", "ui\\campaign ui\\ancillaries\\sword.png"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let icons = IconUrls { loaded: &loaded, generation: 3 };
    let detail = build_detail(&base, &m.localizations, "anc_1", None, &icons).unwrap();
    assert_eq!(detail.explanation.as_deref(), Some("Explained"));
    assert_eq!(detail.colour_text.as_deref(), Some("Coloured"));
    assert_eq!(detail.category_name, "Bee");
    assert_eq!(detail.subcategory_name.as_deref(), Some("Zeta"));
    assert!(detail.has_info_row);
    assert_eq!(detail.icon_url.as_deref(), Some("whmm://icon/3/ui%5Ccampaign%20ui%5Cancillaries%5Csword.png"));
    assert_eq!(detail.effects[1].icon_url.as_deref(), Some("whmm://icon/3/ui%5Ccampaign%20ui%5Ceffect_bundles%5Cspeed.png"));
    assert_eq!(detail.effects[0].icon_url, None, "bad.png was not loaded");
    assert!(build_detail(&base, &m.localizations, "nope", None, &icons).is_none());
    let anc2 = build_detail(&base, &m.localizations, "anc_2", None, &icons).unwrap();
    assert_eq!(anc2.explanation, None);
    assert!(anc2.has_info_row);
    // the pending loc text does not reach the explanation
    let p = pending(&[("__loc__", &[("l", "", &[("key", "ancillaries_explanation_text_anc_1"), ("text", "New text")], None)])]);
    let d = apply(&m, &p).unwrap();
    assert_eq!(build_detail(&d, &m.localizations, "anc_1", Some(&p), &icons).unwrap().explanation.as_deref(), Some("Explained"));

    let catalog = build_catalog(&base, &icons);
    assert_eq!(catalog.categories[1].icon_url.as_deref(), Some("whmm://icon/3/ui%5Cskins%5Cdefault%5Cicon_b.png"));
    assert_eq!(catalog.categories[0].icon_url, None);
    // only loaded type icons: sword and a, sorted by file name
    let names: Vec<&str> = catalog.icons.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, ["a", "Sword"]);
    assert_eq!(catalog.types.len(), 3);
    assert_eq!(catalog.types[2].key, "t_sword");
    assert!(catalog.types[2].icon_url.is_some() && catalog.types[1].icon_url.is_none());
    assert_eq!(catalog.effects.iter().filter(|e| e.icon_url.is_some()).count(), 1);
    let json = serde_json::to_value(&catalog).unwrap();
    assert_eq!(json["nextNumericIds"], serde_json::json!({}));
    assert!(json["ancillaries"][0].get("iconUrl").is_none());
    assert_eq!(json["ancillaries"][0]["uniquenessScore"], 10);
    assert!(json.get("dbPackPath").is_none());
    // the icon plan: normalised, deduplicated
    let wanted = wanted_icon_paths(&base);
    assert_eq!(
        wanted,
        [
            "ui\\campaign ui\\ancillaries\\a.png",
            "ui\\campaign ui\\ancillaries\\sword.png",
            "ui\\skins\\default\\icon_b.png",
            "ui\\campaign ui\\effect_bundles\\bad.png",
            "ui\\campaign ui\\effect_bundles\\speed.png",
        ]
    );
}

#[test]
fn validation_reports_the_issues_of_the_pending_rows() {
    let (_, base) = base();
    let p = pending(&[
        (
            "ancillaries_tables",
            &[
                ("a", "", &[("key", "anc_1"), ("category", "a_cat"), ("subcategory", "sub_a"), ("type", "t_a")], Some("newAncillary")),
                ("b", "", &[("key", "anc_1"), ("category", "gone"), ("type", "t_a")], Some("editAncillary")),
                ("c", "", &[("key", ""), ("category", "a_cat")], None),
                ("d", "", &[("key", "fresh"), ("category", "new_cat"), ("type", "new_type")], None),
            ],
        ),
        ("ancillaries_categories_tables", &[("e", "", &[("category", "new_cat")], None)]),
        ("ancillary_info_tables", &[("f", "", &[("ancillary", "fresh")], None)]),
        ("ancillary_to_effects_tables", &[("g", "", &[("ancillary", "nobody"), ("effect", "eff_speed")], None), ("h", "", &[("ancillary", "anc_1"), ("effect", "eff_speed")], None)]),
        ("__loc__", &[("i", "", &[("key", "")], None), ("j", "", &[("key", "x")], None), ("k", "", &[("key", "x")], None)]),
    ]);
    let issues = validate_rows(&base, &p);
    let got: Vec<(&str, &str, &str, AncillariesRowIssueKind)> =
        issues.iter().map(|i| (i.row_id.as_str(), i.table.as_str(), i.column.as_str(), i.kind)).collect();
    use AncillariesRowIssueKind::*;
    assert_eq!(
        got,
        [
            ("a", "ancillaries_tables", "key", OverridesExisting),
            ("b", "ancillaries_tables", "key", DuplicateKey),
            ("b", "ancillaries_tables", "category", DanglingReference),
            ("c", "ancillaries_tables", "key", MissingKey),
            ("d", "ancillaries_tables", "type", DanglingReference),
            ("g", "ancillary_to_effects_tables", "ancillary", DanglingReference),
            ("i", "__loc__", "key", MissingKey),
            ("k", "__loc__", "key", DuplicateKey),
        ]
    );
    assert_eq!(issues[2].message, "No category named gone.");
    assert_eq!(issues[0].message, "anc_1 already exists; this row replaces it rather than adding one.");
    assert_eq!(issues[3].message, "key is empty; it is what names this row.");
    assert!(!issues.iter().any(|i| i.row_id == "d" && i.kind == MissingInfoRow), "d has an info row");
    let no_info = pending(&[("ancillaries_tables", &[("z", "", &[("key", "lonely"), ("category", "a_cat"), ("type", "t_a")], None)])]);
    let issues = validate_rows(&base, &no_info);
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].kind, MissingInfoRow);
    assert_eq!(issues[0].message, "No ancillary_info_tables row for lonely; the game drops ancillaries without one.");
    assert_eq!(serde_json::to_value(&issues[0]).unwrap()["kind"], "missingInfoRow");
}

fn tmp(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("whmm-anc-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_core_cache_hits_and_each_key_part_misses() {
    let dir = tmp("core");
    let file = dir.join("pack.bin");
    std::fs::write(&file, b"x").unwrap();
    let id = PackIdentity::of(file.to_str().unwrap()).unwrap();
    let key = CoreKey::new("wh3", "1.0.0", "hash", std::slice::from_ref(&id));
    let path = dir.join("core.bin").to_string_lossy().into_owned();
    let mut core = vanilla();
    core.localizations = vanilla_loc().into_iter().collect();
    assert!(cache::load(&path, &key).is_none());
    cache::save(&path, &key, &core).unwrap();
    let loaded = cache::load(&path, &key).expect("hit");
    assert_eq!(loaded.localizations, core.localizations);
    assert_eq!(loaded.tables[6][0].rows, 6);
    let mut other = id.clone();
    other.size += 1;
    for (what, k) in [
        ("game", CoreKey::new("wh2", "1.0.0", "hash", std::slice::from_ref(&id))),
        ("app version", CoreKey::new("wh3", "2.0.0", "hash", std::slice::from_ref(&id))),
        ("schema", CoreKey::new("wh3", "1.0.0", "other", std::slice::from_ref(&id))),
        ("pack size", CoreKey::new("wh3", "1.0.0", "hash", std::slice::from_ref(&other))),
        ("extra pack", CoreKey::new("wh3", "1.0.0", "hash", &[id.clone(), id.clone()])),
    ] {
        assert!(cache::load(&path, &k).is_none(), "{what} must miss");
    }
    // corrupt, truncated and an inconsistent core are misses
    std::fs::write(&path, b"garbage").unwrap();
    assert!(cache::load(&path, &key).is_none());
    let mut broken = core.clone();
    broken.tables[0][0].rows = 99;
    cache::save(&path, &key, &broken).unwrap();
    assert!(cache::load(&path, &key).is_none());
    let mut short = core.clone();
    short.tables.pop();
    cache::save(&path, &key, &short).unwrap();
    assert!(cache::load(&path, &key).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_model_cache_round_trips_and_misses() {
    let dir = tmp("model");
    let path = dir.join("model.bin").to_string_lossy().into_owned();
    let (m, d) = base();
    let plan = vec![IconLoad { path: "ui\\a.png".into(), pack_path: "x.pack".into() }];
    let icons = vec![IconBytes { path: "ui\\a.png".into(), bytes: vec![1, 2, 3].into() }, IconBytes { path: "ui\\b.png".into(), bytes: Vec::new().into() }];
    model_cache::save(&path, "sig", "1.0.0", &d, &m.localizations, &m.origins, &m.tables, &plan, &icons).unwrap();
    let hit = model_cache::load(&path, "sig", "1.0.0").expect("hit");
    assert_eq!(serde_json::to_value(&hit.data).unwrap(), serde_json::to_value(&d).unwrap());
    assert_eq!(hit.localizations, m.localizations);
    assert_eq!(hit.icons, icons);
    assert_eq!(hit.icon_load_plan, plan);
    let tables = hit.tables.decode().unwrap();
    assert_eq!(tables.len(), 8);
    assert_eq!(tables[0][0].rows, 3);
    // the decoded tables rebuild the same data
    let again = Merged { tables, localizations: hit.localizations.clone(), origins: hit.origins.clone() };
    assert_eq!(serde_json::to_value(build_merged(&again)).unwrap(), serde_json::to_value(&d).unwrap());
    assert!(model_cache::load(&path, "other", "1.0.0").is_none());
    assert!(model_cache::load(&path, "sig", "2.0.0").is_none());
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "truncated");
    let mut longer = bytes.clone();
    longer.push(0);
    std::fs::write(&path, &longer).unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none(), "trailing bytes");
    std::fs::write(&path, b"garbage").unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none());
    std::fs::write(&path, b"").unwrap();
    assert!(model_cache::load(&path, "sig", "1.0.0").is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_empty_text_stays_empty_in_the_detail() {
    // The vanilla loc keeps empty entries (`trie.get` returns ""): the detail's `explanation` serialises as `""`.
    let (mut m, base) = base();
    m.localizations.insert("ancillaries_explanation_text_anc_1".into(), String::new());
    let loaded: HashSet<String> = HashSet::new();
    let icons = IconUrls { loaded: &loaded, generation: 1 };
    let detail = build_detail(&base, &m.localizations, "anc_1", None, &icons).unwrap();
    assert_eq!(detail.explanation.as_deref(), Some(""));
    assert!(serde_json::to_string(&detail).unwrap().contains("\"explanation\":\"\""));
    assert_eq!(detail.colour_text.as_deref(), Some("Coloured"));
    // a key nobody defines has no text at all
    let missing = build_detail(&base, &m.localizations, "anc_2", None, &icons).unwrap();
    assert_eq!(missing.explanation, None);
}
