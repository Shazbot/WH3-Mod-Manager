//! Which units use what, and lookups whose cases the parity corpus does not hold. Ports the applicable cases of
//! `test/automation/{lookups,advanced}.node.test.ts`.
mod common;
#[path = "common/db.rs"]
mod db;

use common::{context, Workspace};
use db::{db, db_file, file, loc, write_pack, Entry};
use serde_json::{json, Value as J};
use whmm_automation::registry::execute;
use whmm_automation::{Code, Json};

fn run(request: J) -> J {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    match execute(&context(None, None), &input) {
        Ok(outcome) => serde_json::from_str(&outcome.data.to_json()).unwrap(),
        Err(error) => panic!("{}: {error}", request["operation"]),
    }
}

fn fail(request: J) -> (Code, String) {
    let input: Json = serde_json::from_str(&request.to_string()).unwrap();
    let error = match execute(&context(None, None), &input) {
        Ok(_) => panic!("{} succeeded", request["operation"]),
        Err(error) => error,
    };
    (error.code, error.to_string())
}

fn land(key: &str) -> J {
    json!({"key": key, "category": "inf_melee", "class": "inf"})
}

fn main_unit(key: &str, land_key: &str) -> J {
    json!({"unit": key, "land_unit": land_key, "caste": "melee_infantry", "num_men": 60,
           "ui_unit_group_land": "group"})
}

const VMD: &str = "variantmeshes\\variantmeshdefinitions";

fn mesh(name: &str, content: &str) -> Entry {
    file(&format!("{VMD}\\{name}"), content.as_bytes())
}

fn loads(path: &str) -> String {
    format!("<root><source>{path}</source></root>")
}

/// The items of a page that hold `key` under `field`.
fn with<'a>(items: &'a J, field: &str, key: &str) -> &'a J {
    items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item[field] == key)
        .unwrap_or_else(|| panic!("no {key} in {items}"))
}

#[test]
fn composite_localised_keys_keep_every_match() {
    let space = Workspace::new();
    let source = space.path("compound.pack");
    let table = "custom_loading_screen_components";
    let label = |second: &str, first: &str| format!("{table}_localised_text_{second}{first}");
    let row = |first: &str, second: &str| json!({"component_id": first, "custom_loading_screen_key": second});
    write_pack(
        &source,
        &[
            db(table, &[row("a", "b"), row("ab", ""), row("ba", "")]),
            loc(&[
                (&label("b", "a"), "Shared"),
                (&label("", "ab"), "Shared"),
                ("unmatched_label_x", "Shared"),
            ]),
        ],
    );
    let report = space.path("lookup.json");
    let first = run(
        json!({"operation": "localization_lookup", "packPaths": [&source], "query": "Shared",
               "limit": 1, "reportPath": &report}),
    );
    assert_eq!(first["total"], 3, "{first}");
    assert_eq!(first["hasMore"], true);
    let full: J = serde_json::from_slice(&std::fs::read(&report).unwrap()).unwrap();
    // "ba" is the key of two rows: of `ab`+`""`'s text order and of `a`+`b`.
    let shared = with(&full["items"], "locKey", &label("b", "a"));
    assert_eq!(
        shared["dbReferences"].as_array().unwrap().len(),
        2,
        "{shared}"
    );
    assert_eq!(
        shared["dbReferences"][0]["keys"],
        json!({"component_id": "a", "custom_loading_screen_key": "b"})
    );
    assert_eq!(
        with(&full["items"], "locKey", "unmatched_label_x")["dbReferences"],
        json!([])
    );
    let clipped = run(
        json!({"operation": "localization_lookup", "packPaths": [&source], "searchBy": "locKey",
               "query": label("b", "a"), "referenceLimit": 1}),
    );
    let item = &clipped["items"][0];
    assert_eq!(item["dbReferenceCount"], 2, "{item}");
    assert_eq!(item["dbReferencesTruncated"], true);
    assert_eq!(item["dbReferences"].as_array().unwrap().len(), 1);
}

#[test]
fn roster_scope_and_campaign_rules_come_from_their_own_tables() {
    let space = Workspace::new();
    let source = space.path("units.pack");
    write_pack(
        &source,
        &[
            db("land_units", &[land("land_key")]),
            db("main_units", &[main_unit("main_key", "land_key")]),
            db(
                "units_custom_battle_permissions",
                &[json!({"unit": "main_key", "faction": "faction_a"})],
            ),
            db(
                "unit_variants",
                &[json!({"unit": "land_key", "variant": "visual", "unit_card": "card"})],
            ),
            db(
                "variants",
                &[json!({"variant_name": "visual", "variant_filename": "test"})],
            ),
            db(
                "factions",
                &[json!({"key": "faction_a", "subculture": "sub_a"})],
            ),
            db(
                "cultures_subcultures",
                &[json!({"subculture": "sub_a", "culture": "culture_a"})],
            ),
            db(
                "building_units_allowed",
                &[
                    json!({"unit": "main_key", "building": "barracks", "faction": "faction_a",
                         "enabled": false}),
                ],
            ),
            db(
                "units_to_exclusive_faction_permissions",
                &[json!({"key": "main_key", "faction": "faction_a", "allowed": false})],
            ),
            db(
                "ui_unit_groupings",
                &[json!({"key": "group", "parent_group": "commander"})],
            ),
            db("ui_unit_group_parents", &[json!({"key": "commander"})]),
            loc(&[("land_units_onscreen_name_land_key", "Swordsmen")]),
            mesh(
                "test.variantmeshdefinition",
                &loads("variantmeshes/variantmeshdefinitions/test_model.wsmodel"),
            ),
            mesh("test_model.wsmodel", "<root/>"),
        ],
    );
    let unit = |extra: J| {
        let mut request = json!({"operation": "unit_resolve", "packPaths": [&source]});
        request
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        run(request)
    };
    let found = unit(json!({"query": "Swordsmen", "searchBy": "text"}));
    assert_eq!(found["total"], 1, "{found}");
    let item = &found["items"][0];
    assert_eq!(item["mainUnitKey"], "main_key");
    assert_eq!(item["landUnitKey"], "land_key");
    assert_eq!(item["optimization"]["category"], "Lord");
    assert_eq!(item["optimization"]["rawCounts"]["men"], 60);
    assert_eq!(item["roster"]["scopeSource"], "customBattlePermissions");
    assert_eq!(item["roster"]["unscoped"], false);
    assert_eq!(item["roster"]["cultures"], json!(["culture_a"]));
    assert_eq!(item["roster"]["subcultures"], json!(["sub_a"]));
    assert_eq!(item["roster"]["factions"]["total"], 1);
    let campaign = &item["campaignRecruitment"];
    assert_eq!(campaign["status"], "rulesOnly", "{campaign}");
    assert_eq!(campaign["buildings"]["items"][0]["row"]["enabled"], false);
    assert_eq!(
        campaign["exclusiveFactionPermissions"]["items"][0]["row"]["allowed"],
        false
    );
    assert_eq!(item["visuals"]["variants"]["items"][0]["status"], "found");
    assert_eq!(found["complete"], false);

    for extra in [
        json!({"query": "visual", "searchBy": "variant"}),
        json!({"query": format!("{VMD}\\test.variantmeshdefinition"), "searchBy": "mesh"}),
        json!({"query": "test.variantmeshdefinition", "searchBy": "mesh", "match": "contains"}),
        json!({"query": "test_model", "searchBy": "mesh", "match": "contains"}),
    ] {
        let found = unit(extra.clone());
        assert_eq!(found["total"], 1, "{extra}: {found}");
        assert_eq!(found["items"][0]["mainUnitKey"], "main_key");
    }
    let batch = unit(
        json!({"queries": ["test_model", "test.variantmeshdefinition"], "searchBy": "mesh",
               "match": "contains"}),
    );
    for result in batch["results"].as_array().unwrap() {
        assert_eq!(result["total"], 1, "{batch}");
        assert_eq!(result["items"][0]["mainUnitKey"], "main_key");
    }
}

#[test]
fn the_first_db_subfile_wins_and_a_land_unit_alone_is_reported() {
    let space = Workspace::new();
    let source = space.path("precedence.pack");
    write_pack(
        &source,
        &[
            db("land_units", &[land("orphan")]),
            db_file("main_units", "z", &[main_unit("main", "wrong")]),
            db_file("main_units", "a", &[main_unit("main", "orphan")]),
        ],
    );
    let found =
        run(json!({"operation": "unit_resolve", "packPaths": [&source], "query": "orphan"}));
    assert_eq!(found["total"], 1, "{found}");
    assert_eq!(found["items"][0]["mainUnitKey"], "main");
    assert_eq!(
        found["items"][0]["mainUnit"]["filePath"],
        "db\\main_units_tables\\a"
    );

    let alone = space.path("orphan.pack");
    write_pack(&alone, &[db("land_units", &[land("orphan")])]);
    let found = run(json!({"operation": "unit_resolve", "packPaths": [&alone], "query": "orphan"}));
    let item = &found["items"][0];
    assert_eq!(item["mainUnitKey"], J::Null, "{item}");
    assert_eq!(item["optimization"]["issues"][0]["code"], "NO_MAIN_UNIT");
}

const SHARED: &str = "textures\\shared.dds";

/// A unit whose mesh definition loads a WS model that uses the shared texture.
fn unit_of(unit: &str, land_key: &str, name: &str) -> Vec<Entry> {
    let variant = format!("variant_{unit}");
    vec![
        db_file(
            "main_units",
            &format!("{name}_main"),
            &[main_unit(unit, land_key)],
        ),
        db_file("land_units", &format!("{name}_land"), &[land(land_key)]),
        db_file(
            "unit_variants",
            &format!("{name}_unit_variants"),
            &[
                json!({"unit": land_key, "faction": format!("faction_{unit}"), "variant": variant,
                     "name": unit}),
            ],
        ),
        db_file(
            "variants",
            &format!("{name}_variants"),
            &[json!({"variant_name": variant, "variant_filename": name})],
        ),
        mesh(
            &format!("{name}.variantmeshdefinition"),
            &loads(&format!(
                "variantmeshes/variantmeshdefinitions/{name}.wsmodel"
            )),
        ),
        mesh(&format!("{name}.wsmodel"), &loads("textures/shared.dds")),
    ]
}

#[test]
fn mod_roots_are_kept_before_vanilla_ones() {
    let space = Workspace::new();
    let vanilla = space.path("vanilla.pack");
    let support = space.path("mod.pack");
    let target = space.path("target.pack");
    write_pack(
        &vanilla,
        &unit_of("unit_vanilla", "land_vanilla", "vanilla_root"),
    );
    write_pack(&support, &unit_of("unit_mod", "land_mod", "mod_root"));
    write_pack(&target, &[file(SHARED, b"target")]);
    let users = |max_roots: Option<u32>| {
        let mut request = json!({"operation": "asset_users", "packPath": &target,
            "packPaths": [&support], "vanillaPackPaths": [&vanilla], "targetPath": SHARED});
        if let Some(max) = max_roots {
            request["maxRoots"] = json!(max);
        }
        run(request)
    };
    let full = users(None);
    with(&full["users"], "mainUnitKey", "unit_mod");
    with(&full["users"], "mainUnitKey", "unit_vanilla");
    let limited = users(Some(1));
    assert_eq!(limited["usageComplete"], false, "{limited}");
    assert_eq!(limited["coverage"]["roots"]["unique"], 2);
    assert_eq!(limited["coverage"]["roots"]["selected"], 1);
    assert_eq!(limited["users"].as_array().unwrap().len(), 1);
    assert_eq!(limited["users"][0]["mainUnitKey"], "unit_mod");
}

#[test]
fn missing_optional_tables_differ_from_unresolved_visuals_of_a_unit() {
    let space = Workspace::new();
    let support = space.path("support.pack");
    let target = space.path("target.pack");
    write_pack(&target, &[file(SHARED, b"target")]);
    let users = |mount: &str, variant: &str| {
        let mut land_row = land("land_a");
        land_row["mount"] = json!(mount);
        write_pack(
            &support,
            &[
                db("main_units", &[main_unit("unit_a", "land_a")]),
                db("land_units", &[land_row]),
                db(
                    "unit_variants",
                    &[
                        json!({"unit": "land_a", "faction": "faction_a", "variant": variant, "name": "A"}),
                    ],
                ),
                db(
                    "variants",
                    &[json!({"variant_name": "variant_a", "variant_filename": "unit_a"})],
                ),
                mesh(
                    "unit_a.variantmeshdefinition",
                    &loads("variantmeshes/variantmeshdefinitions/unit_a.wsmodel"),
                ),
                mesh("unit_a.wsmodel", &loads("textures/shared.dds")),
            ],
        );
        run(
            json!({"operation": "asset_users", "packPath": &target, "packPaths": [&support],
                   "targetPath": SHARED}),
        )
    };
    let optional = users("", "variant_a");
    assert_eq!(optional["usageComplete"], true, "{optional}");
    assert_eq!(optional["metadataComplete"], false);
    assert_eq!(optional["complete"], false);
    let missing = optional["metadataCoverage"]["missingTables"]
        .as_array()
        .unwrap();
    assert!(
        missing.contains(&json!("units_custom_battle_permissions")),
        "{optional}"
    );
    assert!(!optional["usageDiagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "UNIT_VISUAL_JOIN_TABLE_MISSING"
            && d["path"] == "db\\units_custom_battle_permissions_tables"));

    for (mount, variant, message) in [
        ("missing_mount", "variant_a", "Mount missing_mount"),
        ("", "missing_variant", "Variant missing_variant"),
    ] {
        let found = users(mount, variant);
        assert_eq!(found["usageComplete"], false, "{found}");
        assert!(
            found["diagnostics"].as_array().unwrap().iter().any(|d| {
                d["code"] == "UNRESOLVED_UNIT_VISUAL"
                    && d["message"].as_str().unwrap().contains(message)
            }),
            "{found}"
        );
    }
}

fn affected(before: &str, after: &str, extra: J) -> J {
    let mut request = json!({"operation": "pack_diff", "beforePath": before, "afterPath": after, "affectedUnits": true});
    request
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    run(request)["affectedUnits"].clone()
}

#[test]
fn an_unscoped_unit_is_listed_once_for_both_states() {
    let space = Workspace::new();
    let (before, after) = (space.path("before.pack"), space.path("after.pack"));
    let entries = |content: &str| {
        vec![
            db(
                "main_units",
                &[
                    json!({"unit": "unscoped_unit", "land_unit": "unscoped_land", "caste": "infantry",
                         "num_men": 100}),
                ],
            ),
            db(
                "land_units",
                &[
                    json!({"key": "unscoped_land", "category": "inf_melee", "class": "melee",
                         "mount": ".", "engine": "."}),
                ],
            ),
            db(
                "unit_variants",
                &[json!({"unit": "unscoped_land", "variant": "unscoped_variant"})],
            ),
            db(
                "variants",
                &[json!({"variant_name": "unscoped_variant", "variant_filename": "unscoped"})],
            ),
            db(
                "units_custom_battle_permissions",
                &[json!({"unit": "unscoped_unit"})],
            ),
            mesh("unscoped.variantmeshdefinition", content),
        ]
    };
    write_pack(&before, &entries("<VARIANT_MESH />"));
    write_pack(
        &after,
        &entries("<VARIANT_MESH><!-- changed --></VARIANT_MESH>"),
    );
    let units = affected(&before, &after, json!({}));
    assert_eq!(units["total"], 1, "{units}");
    assert_eq!(units["items"][0]["unitKey"], "unscoped_unit");
    let states: Vec<&J> = units["items"][0]["states"]
        .as_array()
        .unwrap()
        .iter()
        .map(|state| &state["state"])
        .collect();
    assert_eq!(states, ["before", "after"]);
    let unscoped = &units["checklist"]["unscoped"];
    assert_eq!(unscoped.as_array().unwrap().len(), 1, "{unscoped}");
    assert_eq!(unscoped[0]["unitKey"], "unscoped_unit");
    assert_eq!(unscoped[0]["classification"], "customBattlePermission");
}

#[test]
fn paths_matched_under_a_scan_limit_stay_unresolved_and_count_once() {
    let space = Workspace::new();
    let (before, after) = (space.path("before.pack"), space.path("after.pack"));
    let model = format!("{VMD}\\units\\test.wsmodel");
    let campaign = "art\\campaign\\ships\\transportship06\\ship.rigid_model_v2";
    let entries = |model_bytes: &str, ship: &str| {
        let mut lord = main_unit("limited_unit", "limited_land");
        lord["caste"] = json!("lord");
        let mut land_row = land("limited_land");
        land_row["engine"] = json!("ship_engine");
        vec![
            db("main_units", &[lord]),
            db("land_units", &[land_row]),
            db(
                "unit_variants",
                &[
                    json!({"unit": "limited_land", "faction": "faction_a", "variant": "test_variant",
                         "name": "Test"}),
                ],
            ),
            db(
                "variants",
                &[json!({"variant_name": "test_variant", "variant_filename": "units/test"})],
            ),
            db(
                "battlefield_engines",
                &[json!({"key": "ship_engine", "variant": ".", "model": campaign})],
            ),
            db(
                "units_custom_battle_permissions",
                &[json!({"unit": "limited_unit", "faction": "faction_a"})],
            ),
            db(
                "factions",
                &[json!({"key": "faction_a", "subculture": "sub_a"})],
            ),
            db(
                "cultures_subcultures",
                &[json!({"subculture": "sub_a", "culture": "culture_a"})],
            ),
            loc(&[
                ("land_units_onscreen_name_limited_land", "Limited Lord"),
                ("factions_screen_name_faction_a", "Faction A"),
            ]),
            mesh(
                "units\\test.variantmeshdefinition",
                &loads("variantmeshes/variantmeshdefinitions/units/test.wsmodel"),
            ),
            file(&model, model_bytes.as_bytes()),
            file(campaign, ship.as_bytes()),
        ]
    };
    write_pack(&before, &entries("<root />", "campaign ship"));
    write_pack(
        &after,
        &entries("<root><changed /></root>", "campaign ship updated"),
    );
    let units = affected(&before, &after, json!({"affectedMaxScanSources": 1}));
    with(&units["items"], "unitKey", "limited_unit");
    for path in [model.as_str(), campaign] {
        let coverage = with(&units["changedPathCoverage"], "path", path);
        assert_eq!(coverage["status"], "matched", "{coverage}");
        assert_eq!(coverage["complete"], false);
        assert!(units["unresolvedPaths"]
            .as_array()
            .unwrap()
            .contains(&json!(path)));
    }
    let unit = with(&units["checklist"]["units"], "unitKey", "limited_unit");
    assert_eq!(unit["name"], "Limited Lord", "{unit}");
    assert_eq!(unit["role"], "lord");
    assert_eq!(unit["customBattleFactions"][0]["key"], "faction_a");
    let changed = unit["changedFiles"].as_array().unwrap();
    for path in [model.as_str(), campaign] {
        assert_eq!(
            changed.iter().filter(|f| f["path"] == path).count(),
            1,
            "{unit}"
        );
    }
    assert_eq!(
        unit["changedBytes"],
        "<root><changed /></root>".len() + "campaign ship updated".len()
    );
    let review = with(
        &units["checklist"]["campaignReviewAssets"],
        "path",
        campaign,
    );
    assert_eq!(review["status"], "matched", "{review}");
    assert_eq!(review["complete"], false);
    assert_eq!(review["campaignOnly"], false);
    assert_eq!(review["mappedUnits"][0]["unitKey"], "limited_unit");
}

#[test]
fn unchanged_packs_affect_no_unit() {
    let space = Workspace::new();
    let (before, after) = (space.path("before.pack"), space.path("after.pack"));
    for path in [&before, &after] {
        write_pack(path, &[file("readme.txt", b"same")]);
    }
    let units = affected(&before, &after, json!({}));
    assert_eq!(units["complete"], true, "{units}");
    assert_eq!(units["total"], 0);
    assert_eq!(units["analysis"]["changedPaths"], 0);
    assert_eq!(units["analysis"]["before"]["roots"], 0);
}

#[test]
fn a_mod_provides_over_an_earlier_pack_and_a_cycle_ends() {
    let space = Workspace::new();
    let (low, high) = (space.path("low.pack"), space.path("high.pack"));
    let root = "variantmeshes\\root.variantmeshdefinition";
    write_pack(
        &low,
        &[
            file(root, loads("textures/shared.dds").as_bytes()),
            file(SHARED, b"low texture"),
        ],
    );
    write_pack(&high, &[file(SHARED, b"high texture")]);
    let graph = run(
        json!({"operation": "asset_resolve_references", "packPaths": [&low, &high],
                           "roots": [root]}),
    );
    assert_eq!(graph["complete"], true, "{graph}");
    assert_eq!(graph["edgePage"]["total"], 1);
    assert_eq!(
        with(&graph["nodePage"]["items"], "path", SHARED)["provider"],
        high.as_str()
    );

    let cycle = space.path("cycle.pack");
    write_pack(
        &cycle,
        &[file(
            root,
            format!("<root><definition>{root}</definition></root>").as_bytes(),
        )],
    );
    let graph = run(
        json!({"operation": "asset_resolve_references", "packPaths": [&cycle],
                           "roots": [root]}),
    );
    assert_eq!(graph["complete"], true, "{graph}");
    assert_eq!(graph["nodePage"]["total"], 1);
    assert_eq!(graph["edgePage"]["total"], 1);
}

#[test]
fn row_selectors_are_checked_against_the_schema_of_an_empty_table() {
    let space = Workspace::new();
    let source = space.path("empty.pack");
    write_pack(&source, &[db("factions", &[])]);
    let subset = |field: &str| {
        fail(
            json!({"operation": "pack_subset", "sourcePackPaths": [&source],
            "outputPath": space.path("out.pack"),
            "rows": [{"filePath": "db\\factions_tables\\data",
                      "where": [{"field": field, "op": "eq", "value": "missing"}]}]}),
        )
    };
    let (code, message) = subset("key");
    assert_eq!(code, Code::Validation);
    assert!(message.contains("No rows match"), "{message}");
    let (code, message) = subset("unknown");
    assert_eq!(code, Code::InvalidArgument);
    assert!(
        message.contains("Unknown table field: unknown"),
        "{message}"
    );
}

#[test]
fn a_table_without_keys_is_compared_row_by_row_with_duplicates() {
    let space = Workspace::new();
    let (before, after) = (space.path("before.pack"), space.path("after.pack"));
    let table = "effect_bonus_value_technology_junctions";
    let row = |value: &str| json!({"effect": value});
    write_pack(&before, &[db(table, &[row("A"), row("A")])]);
    write_pack(&after, &[db(table, &[row("A"), row("B")])]);
    let diff = run(
        json!({"operation": "pack_diff", "beforePath": &before, "afterPath": &after,
                          "details": true}),
    );
    let semantic = &diff["files"][0]["semantic"];
    assert_eq!(semantic["mode"], "whole-row-multiset", "{diff}");
    assert_eq!(semantic["addedCount"], 1);
    assert_eq!(semantic["deletedCount"], 1);
    assert_eq!(semantic["modifiedCount"], 0);
    assert_eq!(semantic["totalRecords"], 2);
    assert_eq!(semantic["recordPreview"][0]["kind"], "added");
    assert_eq!(semantic["recordPreview"][0]["record"]["effect"], "B");
    assert_eq!(semantic["recordPreview"][1]["kind"], "deleted");
    assert_eq!(semantic["recordPreview"][1]["record"]["effect"], "A");
}

#[test]
fn a_battlefield_engine_model_is_a_file_although_the_column_refers_to_a_table() {
    let space = Workspace::new();
    let source = space.path("engine.pack");
    let model = "models\\engine.rigid_model_v2";
    write_pack(
        &source,
        &[
            db(
                "battlefield_engines",
                &[json!({"key": "engine_test", "model": model})],
            ),
            file(model, b"not read"),
        ],
    );
    let graph = run(
        json!({"operation": "asset_resolve_references", "packPaths": [&source],
        "roots": [{"filePath": "db\\battlefield_engines_tables\\data",
                   "where": [{"field": "key", "op": "eq", "value": "engine_test"}]}]}),
    );
    let edges = &graph["edgePage"]["items"];
    let edge = with(edges, "sourceField", "model");
    assert_eq!(edge["relationship"], "db-filename", "{graph}");
    assert_eq!(edge["loadMode"], "direct");
    assert!(!graph["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .any(|d| d["code"] == "MISSING_DB_REFERENCE"));
}
