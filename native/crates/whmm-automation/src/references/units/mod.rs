//! The effective-DB joins of `units.ts`, shared by `unit_resolve`, `asset_materials` and the asset user index.
mod index;
mod joins;

use std::collections::{HashMap, HashSet};

use whmm_core::js::cmp_utf16;

use super::localization::{self, matches_lookup, Localization};
use super::rows::{js_text, RowRef, Session, Table};
use super::visual_roots::{is_model_path, UnitRoot};
use super::{resolve_asset, variant_mesh_definition_path, Resolution, Status};
use crate::context::Progress;
use crate::error::Result;
use crate::object;
use crate::policy::normalize_internal_pack_path;
use crate::value::Value;

pub use index::{visual_index, UnitRecord, VisualIndex};
use joins::*;

const TABLES: [&str; 25] = [
    "main_units",
    "land_units",
    "unit_variants",
    "variants",
    "factions",
    "cultures_subcultures",
    "units_custom_battle_permissions",
    "units_to_exclusive_faction_permissions",
    "building_units_allowed",
    "building_culture_variants",
    "mercenary_unit_groups",
    "unit_set_to_unit_junctions",
    "mounts",
    "battlefield_engines",
    "warscape_animated",
    "warscape_animated_lod",
    "land_units_to_extra_engines",
    "ui_unit_groupings",
    "ui_unit_group_parents",
    "agent_subtypes",
    "agent_subtype_subculture_overrides",
    "faction_agent_permitted_subtypes",
    "campaign_character_art_sets",
    "campaign_character_arts",
    "agent_uniforms",
];

/// `Wh3UnitCategoryResolver.Classify`: UI grouping first, then caste, then land category.
pub fn classify(caste: &str, category: &str, ui_group: &str) -> &'static str {
    let key = |value: &str| value.trim().to_lowercase();
    let group = match key(ui_group).as_str() {
        "commander" => Some("Lord"),
        "heroes_agents" => Some("Hero"),
        "infantry" | "missile_infantry" => Some("InfantryMissile"),
        "cavalry_chariots" | "missile_cavalry_chariots" => Some("CavalryChariot"),
        "monster_beasts" | "missile_monster_beasts" | "constructs" => Some("MonsterBeast"),
        "flying_war_machine" | "artillery_war_machines" => Some("ArtilleryWarMachine"),
        _ => None,
    };
    let caste = || match key(caste).as_str() {
        "lord" => Some("Lord"),
        "hero" => Some("Hero"),
        "melee_infantry" | "missile_infantry" | "infantry" => Some("InfantryMissile"),
        "melee_cavalry" | "missile_cavalry" | "cavalry" | "chariot" => Some("CavalryChariot"),
        "monster" | "monstrous_infantry" | "war_beast" => Some("MonsterBeast"),
        "warmachine" | "war_machine" | "artillery" => Some("ArtilleryWarMachine"),
        _ => None,
    };
    let category = || match key(category).as_str() {
        "inf_melee" | "inf_ranged" => Some("InfantryMissile"),
        "cavalry" => Some("CavalryChariot"),
        "war_beast" => Some("MonsterBeast"),
        "artillery" | "war_machine" => Some("ArtilleryWarMachine"),
        _ => None,
    };
    group.or_else(caste).or_else(category).unwrap_or("Unknown")
}

/// `normalizeRootPath`.
pub fn normalize_root_path(path: &str) -> String {
    path.replace('\\', "/").to_lowercase()
}

/// `[...new Set(values.filter(Boolean))].sort()`
fn unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut values: Vec<String> = values.into_iter().filter(|v| !v.is_empty()).collect();
    values.sort_by(|a, b| cmp_utf16(a, b));
    values.dedup();
    values
}

fn bounded(items: Vec<Value>) -> Value {
    object!("total" => items.len(), "items" => items, "truncated" => false)
}

/// `previewDetails`: every bounded list cut to `limit` items.
pub fn preview(value: &Value, limit: usize) -> Value {
    match value {
        Value::Arr(items) => Value::Arr(items.iter().map(|item| preview(item, limit)).collect()),
        Value::Obj(entries) => {
            let total = match value.get("total") {
                Some(Value::Num(total)) => Some(*total),
                _ => None,
            };
            let list = match (total, value.get("items")) {
                (Some(total), Some(Value::Arr(items))) => Some((total, items)),
                _ => None,
            };
            match list {
                // The other properties of a bounded list are kept as they are.
                Some((total, items)) => {
                    let mut out = value.clone();
                    let cut: Vec<Value> = items
                        .iter()
                        .take(limit)
                        .map(|item| preview(item, limit))
                        .collect();
                    out.set("items", cut);
                    out.set("truncated", total > limit as f64);
                    out
                }
                None => Value::Obj(
                    entries
                        .iter()
                        .map(|(key, item)| (key.clone(), preview(item, limit)))
                        .collect(),
                ),
            }
        }
        other => other.clone(),
    }
}

pub struct Query<'q> {
    pub queries: &'q [String],
    pub search_by: &'q str,
    pub contains: bool,
    pub case_sensitive: bool,
}

pub struct Records {
    pub items: Vec<Value>,
    /// The positions in `items` of each query's matches.
    pub by_query: Vec<Vec<usize>>,
    pub missing_tables: Vec<&'static str>,
    pub coverage: Value,
}

/// `resolveUnitRecords`.
pub fn resolve_records(
    session: &mut Session,
    query: Option<&Query>,
    unit_keys: Option<&HashSet<String>>,
) -> Result<Records> {
    let locs = localization::load(session)?;
    let logical: Vec<String> = TABLES
        .iter()
        .map(|table| format!("db\\{table}_tables"))
        .collect();
    session.prefetch(&logical);
    let mut tables = HashMap::new();
    for (table, logical) in TABLES.into_iter().zip(&logical) {
        session.check()?;
        tables.insert(table, session.table(logical)?);
    }
    let missing_tables: Vec<&'static str> = TABLES
        .into_iter()
        .filter(|table| {
            !matches!(*table, "warscape_animated" | "warscape_animated_lod")
                && session
                    .store
                    .env
                    .db_files
                    .get(&format!("db\\{table}_tables"))
                    .is_empty()
        })
        .collect();
    if !missing_tables.is_empty() {
        session.complete = false;
    }
    if missing_tables.contains(&"main_units") || missing_tables.contains(&"land_units") {
        session.complete = false;
        session.warn(
            "MISSING_UNIT_TABLES",
            "Both main_units_tables and land_units_tables are needed for complete unit resolution",
            None,
        );
    }
    let coverage_tables = Value::Obj(
        TABLES
            .iter()
            .map(|table| (format!("{table}_tables"), tables[table].rows.len().into()))
            .collect(),
    );
    let joins = Joins { tables, locs };
    let queries: &[String] = query.map_or(&[], |query| query.queries);
    let mut items: Vec<Value> = Vec::new();
    let mut by_query: Vec<Vec<usize>> = queries.iter().map(|_| Vec::new()).collect();
    let mut incomplete = false;

    let main_units = joins.tables["main_units"].clone();
    let resolver = Resolver {
        joins: &joins,
        session,
    };
    for main in &main_units.rows {
        let main_key = main.text("unit");
        if unit_keys.is_some_and(|keys| !keys.contains(&main_key)) {
            continue;
        }
        session.check()?;
        let land_key = main.text("land_unit");
        let land = joins.find("land_units", "key", &land_key);
        let loc_key = format!("land_units_onscreen_name_{land_key}");
        let localized_name = joins.locs.text(&loc_key);
        let visual_rows = joins.filter("unit_variants", "unit", &land_key);
        let mount_search = joins.find("mounts", "key", &text(&land, "mount"));
        let engine_search = joins.find("battlefield_engines", "key", &text(&land, "engine"));
        let extra_search: Vec<RowRef> = joins
            .filter("land_units_to_extra_engines", "land_unit", &land_key)
            .iter()
            .filter_map(|row| joins.find("battlefield_engines", "key", &row.text("battle_engine")))
            .collect();
        let variant_names = unique(
            visual_rows
                .iter()
                .map(|row| row.text("variant"))
                .chain([
                    text(&mount_search, "variant"),
                    text(&engine_search, "variant"),
                ])
                .chain(extra_search.iter().map(|row| row.text("variant"))),
        );
        let mut mesh_paths = Vec::new();
        for name in &variant_names {
            mesh_paths.push(resolver.variant_path(name)?.1);
        }
        let mesh_paths = unique(mesh_paths);
        let search_by = query.map_or("key", |query| query.search_by);
        let candidates: Vec<String> = match search_by {
            "text" => vec![localized_name.clone().unwrap_or_default()],
            "variant" => variant_names.clone(),
            "mesh" => mesh_paths.iter().map(|p| normalize_root_path(p)).collect(),
            _ => vec![main_key.clone(), land_key.clone()],
        };
        let matched: Vec<usize> = match query {
            Some(query) => queries
                .iter()
                .enumerate()
                .filter(|(_, wanted)| {
                    let wanted = match search_by {
                        "mesh" => normalize_root_path(wanted),
                        _ => wanted.to_string(),
                    };
                    candidates.iter().any(|candidate| {
                        matches_lookup(candidate, &wanted, query.contains, query.case_sensitive)
                    })
                })
                .map(|(index, _)| index)
                .collect(),
            None => Vec::new(),
        };
        if query.is_some() && matched.is_empty() {
            continue;
        }

        let mut issues = Vec::new();
        if land.is_none() {
            issues.push(issue(
                "MISSING_LAND_UNIT",
                format!("Land unit {land_key} was not resolved"),
            ));
        }
        let permissions = joins.filter("units_custom_battle_permissions", "unit", &main_key);
        let scope_rows = match permissions.is_empty() {
            true => &visual_rows,
            false => &permissions,
        };
        let faction_keys = unique(scope_rows.iter().map(|row| row.text("faction")));
        let factions: Vec<Value> = faction_keys
            .iter()
            .map(|key| resolver.faction(key))
            .collect();
        let of_faction = |field: &str| {
            unique(
                factions
                    .iter()
                    .map(|faction| faction.get(field).map_or_else(String::new, js_text)),
            )
        };
        let (subcultures, cultures) = (of_faction("subculture"), of_faction("culture"));
        let caste = main.text("caste");
        let land_category = text(&land, "category");
        let group = joins.find("ui_unit_groupings", "key", &main.text("ui_unit_group_land"));
        let parent = text(&group, "parent_group");
        let ui_group = match joins.find("ui_unit_group_parents", "key", &parent) {
            Some(_) => parent,
            None => String::new(),
        };
        let category = classify(&caste, &land_category, &ui_group);

        let mut variants = Vec::new();
        for row in &visual_rows {
            let mut value = object!(
                "faction" => row.text("faction"),
                "name" => row.text("name"),
                "unitCard" => row.text("unit_card"),
            );
            if let Value::Obj(entries) = resolver.variant(&row.text("variant"))? {
                for (key, item) in entries {
                    value.set(&key, item);
                }
            }
            value.set("evidence", resolver.evidence(row));
            variants.push(value);
        }
        for variant in &variants {
            let status = status_of(variant).unwrap_or_default();
            if status != "found" {
                let name = variant.get("variantName").map_or_else(String::new, js_text);
                issues.push(issue(
                    "UNRESOLVED_UNIT_VISUAL",
                    format!("Variant {name} has status {status}"),
                ));
            }
        }
        let dotless = |key: String| if key == "." { String::new() } else { key };
        let mount_key = dotless(text(&land, "mount"));
        let mount = (!mount_key.is_empty())
            .then(|| joins.find("mounts", "key", &mount_key))
            .flatten();
        let engine_key = dotless(text(&land, "engine"));
        let engine = (!engine_key.is_empty())
            .then(|| joins.find("battlefield_engines", "key", &engine_key))
            .flatten();
        let mount_variant = match &mount {
            Some(row) => Some(resolver.variant(&row.text("variant"))?),
            None => None,
        };
        let engine_variant = match &engine {
            Some(row) => Some(resolver.variant(&row.text("variant"))?),
            None => None,
        };
        let engine_model = resolver.engine_model(&engine)?;
        if !mount_key.is_empty() && mount.is_none() {
            issues.push(issue(
                "MISSING_MOUNT",
                format!("Mount {mount_key} was not resolved"),
            ));
        }
        if !engine_key.is_empty() && engine.is_none() {
            issues.push(issue(
                "MISSING_ENGINE",
                format!("Engine {engine_key} was not resolved"),
            ));
        }
        if let Some(status) = status_of(&engine_model).filter(|status| *status != "found") {
            issues.push(issue(
                "UNRESOLVED_ENGINE_MODEL",
                format!("Engine {engine_key} model chain has status {status}"),
            ));
        }
        let buildings: Vec<Value> = joins
            .filter("building_units_allowed", "unit", &main_key)
            .iter()
            .map(|row| {
                let cultures = joins.filter(
                    "building_culture_variants",
                    "building",
                    &row.text("building"),
                );
                with(
                    resolver.evidence(row),
                    "cultureVariants",
                    resolver.evidence_list(&cultures),
                )
            })
            .collect();
        let exclusive = joins.filter("units_to_exclusive_faction_permissions", "key", &main_key);
        let class = text(&land, "class");
        let criteria = [
            ("unit_record", main_key.as_str()),
            ("unit_caste", caste.as_str()),
            ("unit_category", land_category.as_str()),
            ("unit_class", class.as_str()),
        ];
        let unit_sets: Vec<RowRef> = joins
            .matching(
                "unit_set_to_unit_junctions",
                criteria.into_iter().filter(|(_, value)| !value.is_empty()),
            )
            .into_iter()
            .filter(|row| {
                criteria
                    .iter()
                    .any(|(field, _)| !row.text(field).is_empty())
                    && criteria.iter().all(|(field, value)| {
                        let cell = row.text(field);
                        cell.is_empty() || cell.to_lowercase() == value.to_lowercase()
                    })
            })
            .collect();
        let subtype_rows = joins.filter("agent_subtypes", "associated_unit_override", &main_key);
        let overrides = joins.filter(
            "agent_subtype_subculture_overrides",
            "associated_unit_override",
            &main_key,
        );
        let subtypes = unique(
            subtype_rows
                .iter()
                .map(|row| row.text("key"))
                .chain(overrides.iter().map(|row| row.text("subtype"))),
        );
        let art_sets = joins.matching(
            "campaign_character_art_sets",
            subtypes.iter().map(|key| ("agent_subtype", key.as_str())),
        );
        let art_set_ids: Vec<String> = art_sets.iter().map(|set| set.text("art_set_id")).collect();
        let arts = joins.matching(
            "campaign_character_arts",
            art_set_ids.iter().map(|id| ("art_set_id", id.as_str())),
        );
        let uniform_names = unique(
            permissions
                .iter()
                .map(|row| row.text("general_uniform"))
                .chain(arts.iter().flat_map(|row| {
                    ["uniform", "sea_uniform", "navy_uniform"].map(|field| row.text(field))
                })),
        );
        let mut uniforms = Vec::new();
        for key in &uniform_names {
            let row = joins.find("agent_uniforms", "uniform_name", key);
            let battle = text(&row, "battle_filename");
            let Some(row) = row else {
                issues.push(issue(
                    "MISSING_AGENT_UNIFORM",
                    format!("Agent uniform {key} was not resolved"),
                ));
                uniforms.push(object!("key" => key, "missing" => true));
                continue;
            };
            let name = match !battle.is_empty() && battle != "." {
                true => battle,
                false => row.text("filename"),
            };
            let variant = resolver.variant(&name)?;
            if let Some(status) = status_of(&variant).filter(|status| *status != "found") {
                issues.push(issue(
                    "UNRESOLVED_CHARACTER_UNIFORM",
                    format!("Agent uniform {key} variant has status {status}"),
                ));
            }
            uniforms.push(object!(
                "key" => key,
                "evidence" => resolver.evidence(&row),
                "battleVariant" => variant,
            ));
        }
        let mut extra_engines = Vec::new();
        for row in joins.filter("land_units_to_extra_engines", "land_unit", &land_key) {
            let wanted = row.text("battle_engine");
            let extra = joins.find("battlefield_engines", "key", &wanted);
            let model = resolver.engine_model(&extra)?;
            if extra.is_none() {
                issues.push(issue(
                    "MISSING_EXTRA_ENGINE",
                    format!("Extra engine {wanted} was not resolved"),
                ));
            }
            let variant = match &extra {
                Some(extra) => Some(resolver.variant(&extra.text("variant"))?),
                None => None,
            };
            if let Some(status) = variant
                .as_ref()
                .and_then(status_of)
                .filter(|status| *status != "found")
            {
                issues.push(issue(
                    "UNRESOLVED_EXTRA_ENGINE_VARIANT",
                    format!("Extra engine {wanted} variant has status {status}"),
                ));
            }
            if let Some(status) = status_of(&model).filter(|status| *status != "found") {
                issues.push(issue(
                    "UNRESOLVED_EXTRA_ENGINE_MODEL",
                    format!("Extra engine {wanted} model chain has status {status}"),
                ));
            }
            let mut value = object!("evidence" => resolver.evidence(&row));
            match (&extra, variant) {
                (Some(extra), Some(variant)) => {
                    value.set("engine", resolver.evidence(extra));
                    value.set("variant", variant);
                    value.set("model", model);
                }
                _ => value.set("missing", true),
            }
            extra_engines.push(value);
        }
        for (variant, code, what) in [
            (
                &mount_variant,
                "UNRESOLVED_MOUNT_VARIANT",
                ("Mount", &mount_key),
            ),
            (
                &engine_variant,
                "UNRESOLVED_ENGINE_VARIANT",
                ("Engine", &engine_key),
            ),
        ] {
            if let Some(status) = variant
                .as_ref()
                .and_then(status_of)
                .filter(|status| *status != "found")
            {
                issues.push(issue(
                    code,
                    format!("{} {} variant has status {status}", what.0, what.1),
                ));
            }
        }
        incomplete |= !issues.is_empty();

        let permitted: Vec<RowRef> = joins
            .matching(
                "faction_agent_permitted_subtypes",
                subtypes.iter().map(|key| ("subtype", key.as_str())),
            )
            .into_iter()
            .filter(|row| subtypes.contains(&row.text("subtype")))
            .collect();
        let count = |value: &Value| match value {
            Value::Undefined => Value::Null,
            other => other.clone(),
        };
        let of_land = |field: &str| {
            land.as_ref()
                .map_or(Value::Null, |land| count(land.get(field)))
        };
        let mut value = object!(
            "mainUnitKey" => &main_key,
            "landUnitKey" => &land_key,
            "localizedName" => optional(localized_name),
            "locKey" => &loc_key,
        );
        if let Some(evidence) = resolver.localization_evidence(&loc_key) {
            value.set("locEvidence", evidence);
        }
        value.set("mainUnit", resolver.evidence(main));
        value.set(
            "landUnit",
            land.as_ref()
                .map_or(Value::Null, |land| resolver.evidence(land)),
        );
        value.set(
            "roster",
            object!(
                "scopeSource" => if permissions.is_empty() { "visualFallback" } else { "customBattlePermissions" },
                "unscoped" => scope_rows.iter().any(|row| row.text("faction").is_empty()),
                "factions" => bounded(factions),
                "subcultures" => Value::strings(subcultures),
                "cultures" => Value::strings(cultures),
                "permissions" => resolver.evidence_list(&permissions),
            ),
        );
        value.set(
            "campaignRecruitment",
            object!(
                "status" => "rulesOnly",
                "buildings" => bounded(buildings),
                "exclusiveFactionPermissions" => resolver.evidence_list(&exclusive),
                "mercenaryGroups" => resolver.evidence_list(
                    &joins.filter("mercenary_unit_groups", "unit_record", &main_key),
                ),
                "unitSets" => resolver.evidence_list(&unit_sets),
            ),
        );
        value.set(
            "visuals",
            object!(
                "variants" => bounded(variants),
                "mount" => mount.as_ref().map_or(Value::Null, |mount| {
                    with(
                        resolver.evidence(mount),
                        "variant",
                        mount_variant.clone().unwrap_or(Value::Undefined),
                    )
                }),
                "engine" => engine.as_ref().map_or(Value::Null, |engine| {
                    let value = with(
                        resolver.evidence(engine),
                        "variant",
                        engine_variant.clone().unwrap_or(Value::Undefined),
                    );
                    with(value, "model", engine_model.clone())
                }),
                "extraEngines" => bounded(extra_engines),
            ),
        );
        value.set(
            "characters",
            object!(
                "subtypes" => resolver.evidence_list(&subtype_rows),
                "subcultureOverrides" => resolver.evidence_list(&overrides),
                "factionPermissions" => resolver.evidence_list(&permitted),
                "artSets" => resolver.evidence_list(&art_sets),
                "arts" => resolver.evidence_list(&arts),
                "uniforms" => bounded(uniforms),
            ),
        );
        value.set(
            "optimization",
            object!(
                "category" => category,
                "caste" => &caste,
                "landCategory" => &land_category,
                "uiGroup" => &ui_group,
                "rawCounts" => object!(
                    "men" => count(main.get("num_men")),
                    "mounts" => of_land("num_mounts"),
                    "engines" => of_land("num_engines"),
                ),
                "issues" => issues,
            ),
        );
        for index in matched {
            by_query[index].push(items.len());
        }
        items.push(value);
    }

    // A land unit is still found when no main unit refers to it.
    let referenced: HashSet<String> = main_units
        .rows
        .iter()
        .map(|main| main.text("land_unit").to_lowercase())
        .collect();
    for land in &joins.tables["land_units"].rows {
        let key = land.text("key");
        if unit_keys.is_some_and(|keys| !keys.contains(&key))
            || referenced.contains(&key.to_lowercase())
        {
            continue;
        }
        let loc_key = format!("land_units_onscreen_name_{key}");
        let localized_name = joins.locs.text(&loc_key);
        let matched: Vec<usize> = match query {
            Some(query) => queries
                .iter()
                .enumerate()
                .filter(|(_, wanted)| {
                    let candidate = match query.search_by {
                        "text" => localized_name.as_deref().unwrap_or_default(),
                        _ => &key,
                    };
                    matches_lookup(candidate, wanted, query.contains, query.case_sensitive)
                })
                .map(|(index, _)| index)
                .collect(),
            None => Vec::new(),
        };
        if query.is_some() && matched.is_empty() {
            continue;
        }
        incomplete = true;
        let mut value = object!(
            "mainUnitKey" => Value::Null,
            "landUnitKey" => &key,
            "localizedName" => optional(localized_name),
            "locKey" => &loc_key,
        );
        if let Some(evidence) = resolver.localization_evidence(&loc_key) {
            value.set("locEvidence", evidence);
        }
        value.set("landUnit", resolver.evidence(land));
        value.set(
            "optimization",
            object!("issues" => vec![issue(
                "NO_MAIN_UNIT",
                "No main_units row references this land unit".to_string(),
            )]),
        );
        for index in matched {
            by_query[index].push(items.len());
        }
        items.push(value);
    }
    if incomplete {
        session.complete = false;
    }
    Ok(Records {
        items,
        by_query,
        missing_tables,
        coverage: object!(
            "tables" => coverage_tables,
            "campaignRecruitment" => "DB rule evidence only; scripted unlocks, alliances, campaign state, and building availability are not evaluated. Custom-battle permissions are not campaign recruitment guarantees.",
            "optimization" => "Category and raw DB counts plus visual/character joins. Native host scenario scaling, live/dead presence, rigid internals, geometry, LOD, texture, atlas and performance checks are not run.",
            "characterVisuals" => "Candidate art/uniform rows retain faction/subculture/culture conditions; authoritative conditional character-art selection is not evaluated.",
        ),
    })
}
