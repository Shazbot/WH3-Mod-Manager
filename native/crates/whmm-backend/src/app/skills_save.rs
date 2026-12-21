//! `saveSkillsPack` / `saveSkillsChanges`: a whole skill tree as a new node set, or the edits of an existing set, as a
//! pack of generated tables. The model is read once per save by its signature; without it (never built, or replaced)
//! a tree save reads nothing from it and a changes save finds no set.
use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use whmm_core::json::Json;
use whmm_features::skills::extract::SubtypeAndSet;

use super::generated_tables::*;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SkillsSaveArgs {
    /// The skills model to read; absent when the shell has none.
    #[serde(default)]
    #[specta(optional)]
    pub signature: Option<String>,
    /// `JSON.stringify` of the renderer's payload (`SaveSkillsPackPayload` / `SaveSkillsChangesPayload`): the key order
    /// and the difference between absent and `null` matter.
    pub data_json: String,
    /// The clock, for the default table name (`Date.now()`).
    pub now_ms: f64,
}

/// What a save reads of the model.
struct ModelReads {
    /// `subtypeSets` of the payload's subtype (`None`: no model, or a subtype that is not a string).
    sets: Option<Vec<String>>,
    /// The campaign of the set at `subtypeIndex`, `""` when unknown.
    campaign_key: String,
    original_set: Option<SubtypeAndSet>,
    used_node_keys: Vec<String>,
    used_skill_keys: Vec<String>,
}

fn read_model(ctx: &CommandContext, signature: Option<&str>, data: &Json) -> (ModelReads, bool) {
    let mut out = ModelReads {
        sets: None,
        campaign_key: String::new(),
        original_set: None,
        used_node_keys: Vec::new(),
        used_skill_keys: Vec::new(),
    };
    let Some(signature) = signature else { return (out, false) };
    let Ok(model) = crate::skills::model_for(ctx, signature) else { return (out, true) };
    let core = model.core.read().expect("core lock");
    out.used_node_keys = core.node_to_skill.keys().cloned().collect();
    out.used_skill_keys = core.skills.iter().map(|s| s.key.clone()).collect();
    let subtype = match data.get("subtype") {
        None | Some(Json::Null) => "",
        Some(Json::Str(subtype)) => subtype,
        // the old query rejected these arguments
        Some(_) => return (out, false),
    };
    let sets = core.subtypes_to_set.iter().find(|(k, _)| k == subtype).map(|(_, v)| v.clone()).unwrap_or_default();
    let index = match data.get("subtypeIndex") {
        None | Some(Json::Null) => Some(0),
        Some(Json::Num(n)) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Some(*n as usize),
        Some(_) => None,
    };
    if let Some(key) = index.and_then(|index| sets.get(index)) {
        if let Some(set) = core.subtype_and_sets.iter().find(|s| &s.key == key) {
            out.campaign_key = set.campaign_key.clone();
        }
    }
    out.original_set = core.subtype_and_sets.iter().find(|s| s.agent_subtype == subtype).cloned();
    out.sets = Some(sets);
    (out, false)
}

/// `^ui\campaign ui\skills\` and `^ui\battle ui\ability_icons\` are dropped, `/` becomes `\`.
fn normalize_skill_icon_path(path: &Json) -> Result<String, String> {
    if !path.is_truthy() {
        return Ok(String::new());
    }
    let mut path = path.as_str().ok_or("replaceAll is not a function")?.replace('/', "\\");
    for prefix in ["ui\\campaign ui\\skills\\", "ui\\battle ui\\ability_icons\\"] {
        if path.get(..prefix.len()).is_some_and(|head| head.eq_ignore_ascii_case(prefix)) {
            path.drain(..prefix.len());
        }
    }
    Ok(path)
}

fn make_unique(base: String, used: &mut HashSet<String>) -> String {
    let mut key = base.clone();
    let mut suffix = 2u64;
    while used.contains(&key) {
        key = format!("{base}_{suffix}");
        suffix += 1;
    }
    used.insert(key.clone());
    key
}

fn scoped_key(key: String, campaign: &str, faction: Value, subculture: Value) -> String {
    let part = |value: Value| if truthy(value) { text(value) } else { String::new() };
    let scope = format!("{campaign}{}{}", part(faction), part(subculture));
    let scope = whmm_flows::js_coerce::js_trim(&scope);
    if scope.is_empty() {
        key
    } else {
        append_scope_hash(&key, scope)
    }
}

/// The names every save starts with.
struct Names {
    prefix: String,
    set_suffix: String,
    timestamp: String,
    table: String,
}

fn names(save: &SaveContext, data: &Json, now_ms: f64) -> Result<Names, String> {
    let timestamp = or(data.get("generationTimestamp"), &whmm_core::js::number_to_string(now_ms)).to_js_string();
    let set_suffix = format!("skill_set_{}", text(data.get("subtype")));
    let template = trimmed_or(data.get("tableNameTemplate"), "${prefix}_${setSuffix}_${timestamp}")?;
    let table = resolve(template, &save.prefix, &set_suffix, &timestamp, "", "");
    Ok(Names { prefix: save.prefix.clone(), set_suffix, timestamp, table })
}

fn resolve(template: &str, prefix: &str, set_suffix: &str, timestamp: &str, row: &str, column: &str) -> String {
    fill_template(
        template,
        &[
            ("${prefix}", prefix),
            ("${xxx}", prefix),
            ("${setSuffix}", set_suffix),
            ("${yyy}", set_suffix),
            ("${timestamp}", timestamp),
            ("${row}", row),
            ("${r}", row),
            ("${column}", column),
            ("${c}", column),
        ],
    )
}

fn skill_row(key: Value, node: &Json) -> Result<Row, String> {
    let mut out = Row::new();
    set(&mut out, "key", key);
    out.insert("image_path", Json::from(normalize_skill_icon_path(&or(node.get("imgPath"), ""))?));
    out.insert("unlocked_at_rank", Json::from(to_string(Some(&nullish(node.get("unlockRank"), Json::Num(0.0))))?));
    Ok(out)
}

fn effect_rows(rows: &mut Vec<Row>, skill_key: Value, node: &Json) -> Result<(), String> {
    for effect in array_or_empty(node.get("effects"), "effects")? {
        let mut out = Row::new();
        set(&mut out, "character_skill_key", skill_key);
        set(&mut out, "effect_key", effect.get("effectKey"));
        out.insert("effect_scope", or(effect.get("effectScope"), "character_to_character_own"));
        let level = effect.get("level").filter(|v| v.is_truthy()).cloned().unwrap_or(Json::Num(1.0));
        out.insert("level", Json::from(level.to_js_string()));
        out.insert("value", or(effect.get("value"), "0"));
        rows.push(out);
    }
    Ok(())
}

/// The `character_skill_nodes_tables` columns every save writes the same way.
fn node_row(key: Value, skill_key: Value, node: &Json, tier: &str, indent: &str) -> Result<Row, String> {
    let mut out = Row::new();
    set(&mut out, "key", key);
    set(&mut out, "character_skill_key", skill_key);
    out.insert("tier", Json::from(to_string(node.get(tier))?));
    out.insert("indent", Json::from(to_string(node.get(indent))?));
    let hidden = node.get("visibleInUI") == Some(&Json::Bool(false));
    out.insert("visible_in_ui", Json::from(if hidden { "0" } else { "1" }));
    out.insert("faction_key", or(node.get("faction"), ""));
    out.insert("subculture", or(node.get("subculture"), ""));
    let parents = node.get("requiredNumParents").filter(|v| v.is_truthy()).cloned().unwrap_or(Json::Num(0.0));
    out.insert("required_num_parents", Json::from(parents.to_js_string()));
    Ok(out)
}

fn link_row(parent: Value, child: Value, edge: &Json) -> Row {
    let mut out = Row::new();
    set(&mut out, "parent_key", parent);
    set(&mut out, "child_key", child);
    out.insert("link_type", or(edge.get("linkType"), "REQUIRED"));
    out.insert("parent_link_position", or(edge.get("parentLinkPosition"), "1"));
    out.insert("child_link_position", or(edge.get("childLinkPosition"), "1"));
    out.insert("parent_link_position_offset", or(edge.get("parentLinkPositionOffset"), "0"));
    out.insert("child_link_position_offset", or(edge.get("childLinkPositionOffset"), "0"));
    out
}

fn set_item(set_key: &str, item: Value, disabled: bool) -> Row {
    let mut out = row([("set", Json::from(set_key)), ("mod_disabled", Json::from(if disabled { "true" } else { "false" }))]);
    set(&mut out, "item", item);
    out
}

fn skill_loc(rows: &mut Vec<(String, Json)>, skill_key: &str, label: Json, description: Json) {
    rows.push((format!("character_skills_localised_name_{skill_key}"), label));
    rows.push((format!("character_skills_localised_description_{skill_key}"), description));
}

fn save_tree(ctx: &CommandContext, save: &SaveContext, data: &Json, model: ModelReads, now_ms: f64) -> Result<SaveResult, String> {
    let nodes = array(data.get("nodes"), "flatMap")?;
    let names = names(save, data, now_ms)?;
    let Names { prefix: kp, set_suffix, timestamp, table: tn } = &names;

    let mut node_keys: HashMap<String, String> = HashMap::new();
    let mut skill_keys: HashMap<String, Json> = HashMap::new();
    let mut used_node_keys: HashSet<String> = model.used_node_keys.into_iter().collect();
    // reused skills reserve their keys, so a custom template cannot generate the same character skill key
    let mut used_skill_keys: HashSet<String> = model.used_skill_keys.into_iter().collect();
    used_skill_keys.extend(nodes.iter().filter_map(|n| n.get("existingSkillKey")).filter(|k| k.is_truthy()).map(Json::to_js_string));
    let clone_all = truthy(data.get("cloneAllSkills"));
    let is_custom = |node: &Json| !truthy(node.get("existingSkillKey")) || truthy(node.get("cloneSkill"));
    for node in nodes {
        let node_id = text(node.get("nodeId"));
        let key_for = |template: &str| -> Result<String, String> {
            let (row, column) = (to_string(node.get("row"))?, to_string(node.get("column"))?);
            let key = resolve(template, kp, set_suffix, timestamp, &row, &column);
            Ok(scoped_key(key, &model.campaign_key, node.get("faction"), node.get("subculture")))
        };
        let node_template = trimmed_or(data.get("nodeKeyTemplate"), "${prefix}_skill_node_${row}_${column}")?;
        node_keys.insert(node_id.clone(), make_unique(key_for(node_template)?, &mut used_node_keys));
        let skill_key = if !clone_all && !is_custom(node) {
            node.get("existingSkillKey").cloned().unwrap_or(Json::Null)
        } else {
            let skill_template = trimmed_or(data.get("skillKeyTemplate"), "${prefix}_skill_${row}_${column}")?;
            Json::from(make_unique(key_for(skill_template)?, &mut used_skill_keys))
        };
        skill_keys.insert(node_id, skill_key);
    }
    let custom: Vec<&Json> = nodes.iter().filter(|n| clone_all || is_custom(n)).collect();
    let new_set_key = format!("{kp}_{set_suffix}");
    let node_key = |node_id: Value| node_keys.get(&text(node_id)).map(|key| Json::from(key.as_str()));
    let skill_key = |node: &Json| skill_keys.get(&text(node.get("nodeId")));

    let mut tables = GeneratedTables::open(ctx, save)?;
    {
        let original = model.original_set.as_ref();
        let or_default = |field: fn(&SubtypeAndSet) -> &String, fallback: &str| {
            let value = original.map(|set| field(set).as_str()).filter(|v| !v.is_empty());
            Json::from(value.unwrap_or(fallback))
        };
        let mut set_row = row([
            ("key", Json::from(new_set_key.as_str())),
            ("agent_key", or_default(|s| &s.agent_key, "")),
            ("campaign_key", or_default(|s| &s.campaign_key, "")),
            ("faction_key", or_default(|s| &s.faction_key, "")),
            ("subculture", or_default(|s| &s.subculture, "")),
            ("for_army", or_default(|s| &s.for_army, "false")),
            ("for_navy", or_default(|s| &s.for_navy, "false")),
        ]);
        set(&mut set_row, "agent_subtype_key", data.get("subtype"));
        tables.add("character_skill_node_sets_tables", tn, &[set_row])?;
    }
    {
        let rows = custom.iter().map(|node| skill_row(skill_key(node), node)).collect::<Result<Vec<_>, _>>()?;
        tables.add("character_skills_tables", tn, &rows)?;
    }
    {
        let rows = nodes
            .iter()
            .map(|node| node_row(node_key(node.get("nodeId")).as_ref(), skill_key(node), node, "column", "row"))
            .collect::<Result<Vec<_>, _>>()?;
        tables.add_file("character_skill_nodes_tables", tn, &rows)?;
        let items: Vec<Row> =
            nodes.iter().map(|node| set_item(&new_set_key, node_key(node.get("nodeId")).as_ref(), false)).collect();
        tables.add_file("character_skill_node_set_items_tables", tn, &items)?;
    }
    let edges = array(data.get("edges"), "length")?;
    if !edges.is_empty() {
        let rows: Vec<Row> = edges
            .iter()
            .filter_map(|edge| {
                let parent = node_key(edge.get("source")).filter(Json::is_truthy)?;
                let child = node_key(edge.get("target")).filter(Json::is_truthy)?;
                Some(link_row(Some(&parent), Some(&child), edge))
            })
            .collect();
        tables.add("character_skill_node_links_tables", tn, &rows)?;
    }
    {
        let mut rows = Vec::new();
        for node in &custom {
            effect_rows(&mut rows, skill_key(node), node)?;
        }
        tables.add("character_skill_level_to_effects_junctions_tables", tn, &rows)?;
    }
    let locks = array_or_empty(data.get("skillLocks"), "filter")?;
    if !locks.is_empty() {
        let mut rows = Vec::new();
        for lock in locks {
            if !nodes.iter().any(|n| n.get("nodeId") == lock.get("lockedNodeId")) {
                continue;
            }
            let locking = lock.get("lockingSkillKey");
            let locking_node = nodes.iter().find(|n| {
                n.get("skillId") == locking || n.get("existingSkillKey") == locking || n.get("nodeId") == locking
            });
            let skill = locking_node.and_then(skill_key).filter(|k| k.is_truthy());
            let node = node_key(lock.get("lockedNodeId")).filter(Json::is_truthy);
            let mut out = Row::new();
            set(&mut out, "character_skill", skill.or(locking));
            set(&mut out, "character_skill_node", node.as_ref().or(lock.get("lockedNodeId")));
            out.insert("level", Json::from(to_string(lock.get("requiredLevel"))?));
            rows.push(out);
        }
        tables.add("character_skill_nodes_skill_locks_tables", tn, &rows)?;
    }
    {
        let mut rows = Vec::new();
        for node in &custom {
            // an absent label or description cannot be written
            let value = |key: &str| node.get(key).cloned().unwrap_or(Json::Null);
            skill_loc(&mut rows, &text(skill_key(node)), value("label"), value("description"));
        }
        tables.add_loc(tn, LocHeader::RowCountTwice, &rows)?;
    }
    let (path, pack_name) = pack_target(data, &save.data_folder)?;
    write(ctx, &save.game, &path, tables)?;
    Ok(SaveResult::written(path, pack_name))
}

fn save_changes(ctx: &CommandContext, save: &SaveContext, data: &Json, model: ModelReads, now_ms: f64) -> Result<SaveResult, String> {
    let names = names(save, data, now_ms)?;
    let tn = &names.table;
    let index = text(data.get("subtypeIndex"));
    let original_set_key = model
        .sets
        .as_ref()
        .and_then(|sets| sets.iter().enumerate().find(|(i, _)| i.to_string() == index))
        .map(|(_, key)| key.clone())
        .filter(|key| !key.is_empty());
    let Some(original_set_key) = original_set_key else {
        return Ok(SaveResult::failed(format!("No skill set found for {} index {index}", text(data.get("subtype")))));
    };
    let mut tables = GeneratedTables::open(ctx, save)?;
    let overrides = array(data.get("overrideNodes"), "overrideNodes")?;
    let replaced = array(data.get("replacedNodes"), "replacedNodes")?;
    let added = array(data.get("newNodes"), "newNodes")?;
    {
        let mut rows = Vec::new();
        for node in overrides {
            rows.push(node_row(node.get("originalNodeKey"), node.get("characterSkillKey"), node, "tier", "indent")?);
        }
        for node in replaced {
            let skill = node.get("newSkillKey").filter(|k| k.is_truthy()).or(node.get("characterSkillKey"));
            rows.push(node_row(node.get("newNodeKey"), skill, node, "tier", "indent")?);
        }
        for node in added {
            rows.push(node_row(node.get("newNodeKey"), node.get("newSkillKey"), node, "tier", "indent")?);
        }
        tables.add("character_skill_nodes_tables", tn, &rows)?;
    }
    {
        let item = |key: Value, disabled: bool| set_item(&original_set_key, key, disabled);
        let mut rows: Vec<Row> = replaced.iter().map(|node| item(node.get("originalNodeKey"), true)).collect();
        rows.extend(array(data.get("deletedNodeKeys"), "deletedNodeKeys")?.iter().map(|key| item(Some(key), true)));
        rows.extend(replaced.iter().chain(added).map(|node| item(node.get("newNodeKey"), false)));
        tables.add("character_skill_node_set_items_tables", tn, &rows)?;
    }
    let edges = array(data.get("edges"), "length")?;
    if !edges.is_empty() {
        let rows: Vec<Row> =
            edges.iter().map(|edge| link_row(edge.get("parentKey"), edge.get("childKey"), edge)).collect();
        tables.add("character_skill_node_links_tables", tn, &rows)?;
    }
    // New custom skills, plus the cloned or edited skills of replaced nodes (a replacement has a new node key and the
    // original character skill stays untouched).
    let custom: Vec<&Json> = added
        .iter()
        .filter(|n| truthy(n.get("shouldCreateCharacterSkill")))
        .chain(replaced.iter().filter(|n| {
            truthy(n.get("newSkillKey"))
                && ["label", "description", "imgPath", "unlockRank", "effects", "maxLevel"]
                    .iter()
                    .all(|key| n.get(key).is_some())
        }))
        .collect();
    if !custom.is_empty() {
        let rows = custom.iter().map(|node| skill_row(node.get("newSkillKey"), node)).collect::<Result<Vec<_>, _>>()?;
        tables.add("character_skills_tables", tn, &rows)?;
    }
    {
        let mut rows = Vec::new();
        for node in &custom {
            effect_rows(&mut rows, node.get("newSkillKey"), node)?;
        }
        tables.add("character_skill_level_to_effects_junctions_tables", tn, &rows)?;
    }
    let locks = array_or_empty(data.get("skillLocks"), "map")?;
    if !locks.is_empty() {
        let mut rows = Vec::new();
        for lock in locks {
            let mut out = Row::new();
            set(&mut out, "character_skill", lock.get("lockingSkillKey"));
            set(&mut out, "character_skill_node", lock.get("lockedNodeKey"));
            out.insert("level", Json::from(to_string(lock.get("requiredLevel"))?));
            rows.push(out);
        }
        tables.add("character_skill_nodes_skill_locks_tables", tn, &rows)?;
    }
    {
        let mut rows = Vec::new();
        for node in &custom {
            skill_loc(&mut rows, &text(node.get("newSkillKey")), or(node.get("label"), ""), or(node.get("description"), ""));
        }
        tables.add_loc(tn, LocHeader::RowCountTwice, &rows)?;
    }
    if tables.files.is_empty() {
        return Ok(SaveResult::failed("No changes detected"));
    }
    let (path, pack_name) = pack_target(data, &save.data_folder)?;
    write(ctx, &save.game, &path, tables)?;
    Ok(SaveResult::written(path, pack_name))
}

type Save = fn(&CommandContext, &SaveContext, &Json, ModelReads, f64) -> Result<SaveResult, String>;

async fn run(ctx: CommandContext, args: SkillsSaveArgs, label: &'static str, save: Save) -> Result<SaveResult, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let mut model_gone = false;
            let result = (|| {
                let context = save_context(&ctx)?;
                let data = Json::parse(&args.data_json).map_err(|error| error.to_string())?;
                let (model, gone) = read_model(&ctx, args.signature.as_deref(), &data);
                model_gone = gone;
                save(&ctx, &context, &data, model, args.now_ms)
            })();
            let mut result = result.unwrap_or_else(|error: String| {
                log::error!("Failed to save {label}: {error}");
                SaveResult::failed(error)
            });
            result.model_gone = model_gone;
            result
        })
        .await
}

/// A whole skill tree as a new node set.
#[specta::specta]
pub async fn skills_save_pack(ctx: CommandContext, args: SkillsSaveArgs) -> Result<SaveResult, CommandError> {
    run(ctx, args, "skills pack", save_tree).await
}

/// The edits of an existing node set.
#[specta::specta]
pub async fn skills_save_changes(ctx: CommandContext, args: SkillsSaveArgs) -> Result<SaveResult, CommandError> {
    run(ctx, args, "changes pack", save_changes).await
}

pub fn commands() -> Vec<Command> {
    collect_commands![skills_save_pack, skills_save_changes]
}
