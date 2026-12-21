//! `saveTechnologyPack` / `saveTechnologyChanges`: a technology node set (whole, optionally cloned) or the edits of one,
//! as a pack of generated tables. The model is read by its signature; a model that is gone rejects the command with
//! `TECH_MODEL_MISSING` / `TECH_MODEL_STALE` before anything is written, so the shell can rebuild and ask again.
use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use whmm_core::collation;
use whmm_core::json::{Json, JsonObject};
use whmm_features::tech::assemble;
use whmm_features::tech::query;

use super::generated_tables::*;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

const DEFAULT_BUILDING_LEVEL: &str = "wh_main_chs_port_ruin";

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TechSaveArgs {
    pub signature: String,
    /// `JSON.stringify` of the renderer's payload (`SaveTechnologyPackPayload` / `SaveTechnologyChangesPayload`): the
    /// key order and the difference between absent and `null` matter.
    pub data_json: String,
    /// The clock, for `${timestamp}` (`Date.now()`).
    pub now_ms: f64,
}

/// What a save reads of the model: rows by key, lookups and the used unique indexes.
struct View {
    sets: JsonObject,
    set_rows: Json,
    node_rows: Json,
    link_rows: Json,
    technology_rows: Json,
    effect_rows: Json,
    effect_scopes: Json,
    technology_to_effects: Json,
    ui_tab_to_nodes: Json,
    ui_groups: Json,
    used_unique_indexes: HashSet<String>,
    /// The texts of every technology, `{{tr:}}` resolved.
    locs: Json,
}

fn read_view(ctx: &CommandContext, signature: &str) -> Result<Result<View, String>, CommandError> {
    let model = crate::tech::model_for(ctx, signature)?;
    Ok(model.with_loc(|get| {
        let json = |value: &dyn erased::Serialize| -> Result<Json, String> {
            Json::parse(&value.to_text()?).map_err(|error| error.to_string())
        };
        let read = |kind: &str, field: &str, keys: Option<&[String]>| -> Result<Json, String> {
            let answer = json(&query::run(&model.tech, get, kind, keys)?)?;
            Ok(answer.get(field).cloned().unwrap_or_else(|| Json::Obj(JsonObject::new())))
        };
        let mut sets = JsonObject::new();
        for set in assemble::node_sets(&model.tech) {
            let key = set.key.clone();
            sets.insert(key, json(&set)?);
        }
        let technology_rows = read("technologyRows", "rows", None)?;
        let loc_keys: Vec<String> = technology_rows
            .as_obj()
            .into_iter()
            .flat_map(JsonObject::keys)
            .flat_map(|key| {
                ["onscreen_name", "short_description", "long_description"].map(|name| format!("technologies_{name}_{key}"))
            })
            .collect();
        let used = read("usedUniqueIndexes", "uniqueIndexes", None)?;
        Ok(View {
            sets,
            set_rows: read("setRows", "rows", None)?,
            node_rows: read("nodeRows", "rows", None)?,
            link_rows: read("linkRows", "rows", None)?,
            technology_rows,
            effect_rows: read("effectRows", "effectRows", None)?,
            effect_scopes: read("effectScopes", "effectScopes", None)?,
            technology_to_effects: read("technologyToEffects", "technologyToEffects", None)?,
            ui_tab_to_nodes: read("uiTabToNodes", "uiTabToNodes", None)?,
            ui_groups: read("uiGroups", "uiGroups", None)?,
            used_unique_indexes: used.as_arr().into_iter().flatten().map(Json::to_js_string).collect(),
            locs: read("locs", "locs", Some(&loc_keys))?,
        })
    }))
}

mod erased {
    pub(super) trait Serialize {
        fn to_text(&self) -> Result<String, String>;
    }
    impl<T: serde::Serialize> Serialize for T {
        fn to_text(&self) -> Result<String, String> {
            serde_json::to_string(self).map_err(|error| error.to_string())
        }
    }
}

/// A row by the key value (`rows[key]`).
fn lookup<'a>(rows: &'a Json, key: Value) -> Value<'a> {
    rows.get(&text(key))
}

/// A copy of the row (`{...row}`), empty when there is none.
fn copy(row: Value) -> Row {
    row.and_then(Json::as_obj).cloned().unwrap_or_default()
}

/// Draws unique indexes: random ones in `1..0x7fffffff`. Tests (`WHMM_TEST_STATE=1`) count up from
/// `WHMM_TEST_TECH_UNIQUE_INDEX` instead.
struct UniqueIndexes {
    used: HashSet<String>,
    test_next: Option<u64>,
}

impl UniqueIndexes {
    fn new(used: HashSet<String>) -> Self {
        let test = std::env::var("WHMM_TEST_STATE").is_ok_and(|v| v == "1");
        let test_next = test.then(|| std::env::var("WHMM_TEST_TECH_UNIQUE_INDEX").ok()?.parse().ok()).flatten();
        Self { used, test_next }
    }

    fn draw(&mut self) -> u64 {
        if let Some(next) = self.test_next.as_mut() {
            let value = *next;
            *next += 1;
            return value;
        }
        use std::hash::{BuildHasher, Hasher};
        let random = std::collections::hash_map::RandomState::new().build_hasher().finish();
        1 + random % 0x7fff_fffe
    }

    fn allocate(&mut self) -> Json {
        loop {
            let index = self.draw().to_string();
            if self.used.insert(index.clone()) {
                return Json::from(index);
            }
        }
    }
}

/// The file name of an icon path without its folder and picture extension.
fn icon_name(path: Value) -> Result<String, String> {
    if !truthy(path) || trimmed(path)?.is_empty() {
        return Ok(String::new());
    }
    let mut name = trimmed(path)?;
    // `^.*[\\/]` stays on the first line
    let line = name.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(name.len());
    if let Some(separator) = name[..line].rfind(['\\', '/']) {
        name = &name[separator + 1..];
    }
    Ok(strip_picture_extension(name).to_owned())
}

fn strip_picture_extension(name: &str) -> &str {
    for extension in [".png", ".jpg", ".jpeg"] {
        let Some(at) = name.len().checked_sub(extension.len()) else { continue };
        if name.get(at..).is_some_and(|tail| tail.eq_ignore_ascii_case(extension)) {
            return &name[..at];
        }
    }
    name
}

/// `building_level` of a written technology row.
fn building_level(level: Value, original: Value) -> Result<Json, String> {
    if level == Some(&Json::Null) {
        return Ok(Json::from(""));
    }
    let explicit = if truthy(level) { trimmed(level)? } else { "" };
    if !explicit.is_empty() {
        return Ok(Json::from(explicit));
    }
    match original.and_then(Json::as_obj).filter(|row| row.contains_key("building_level")) {
        Some(row) => Ok(or(row.get("building_level"), "")),
        None => Ok(Json::from(DEFAULT_BUILDING_LEVEL)),
    }
}

/// `true` / `false` from a truthiness.
fn flag(value: Value) -> Json {
    Json::from(if truthy(value) { "true" } else { "false" })
}

/// `${key} -> text` with the node set placeholders.
fn resolve(template: &str, prefix: &str, node_set: &str, row: &str, column: &str, timestamp: &str) -> String {
    fill_template(
        template,
        &[
            ("${prefix}", prefix),
            ("${xxx}", prefix),
            ("${nodeSet}", node_set),
            ("${yyy}", node_set),
            ("${timestamp}", timestamp),
            ("${row}", row),
            ("${r}", row),
            ("${column}", column),
            ("${c}", column),
        ],
    )
}

/// `[campaignKey, factionKey]` trimmed: a hash of them is added to a generated key.
fn scoped(key: String, node: &Json) -> Result<String, String> {
    let campaign = opt_trimmed(node.get("campaignKey"))?.unwrap_or("");
    let faction = opt_trimmed(node.get("factionKey"))?.unwrap_or("");
    if campaign.is_empty() && faction.is_empty() {
        return Ok(key);
    }
    let source = Json::Arr(vec![Json::from(campaign), Json::from(faction)]).to_json_string();
    Ok(append_scope_hash(&key, &source))
}

/// Effects as `(effectKey, value)` pairs sorted by key, then value: two lists are the same effects when these match.
fn sort_effects(effects: &mut [(Json, Json)]) {
    effects.sort_by(|a, b| {
        collation::compare(&a.0.to_js_string(), &b.0.to_js_string())
            .then_with(|| collation::compare(&a.1.to_js_string(), &b.1.to_js_string()))
    });
}

/// What makes two new technologies of one key the same one.
fn definition(node: &Json, display_name: Value) -> Result<String, String> {
    let mut effects: Vec<(Json, Json)> = array_or_empty(node.get("effects"), "map")?
        .iter()
        .map(|effect| (effect.get("effectKey").cloned().unwrap_or(Json::Null), or(effect.get("value"), "")))
        .collect();
    sort_effects(&mut effects);
    let empty = || Json::from("");
    let parts = [
        display_name.cloned().unwrap_or(Json::Null),
        nullish(node.get("shortDescription"), empty()),
        nullish(node.get("longDescription"), empty()),
        node.get("researchPointsRequired").cloned().unwrap_or(Json::Null),
        nullish(node.get("iconPath"), empty()),
        Json::Bool(truthy(node.get("isHidden"))),
        nullish(node.get("buildingLevel"), empty()),
        Json::Arr(effects.into_iter().map(|(key, value)| Json::Arr(vec![key, value])).collect()),
    ];
    Ok(Json::Arr(parts.into()).to_json_string())
}

/// The effect rows of one save, one per technology and effect.
#[derive(Default)]
struct EffectRows {
    rows: Vec<Row>,
    seen: HashSet<String>,
    default_scope_count: usize,
}

impl EffectRows {
    /// The scope and the other columns come from the source technology's row of the effect when there is one.
    fn push(&mut self, view: &View, technology: Value, effects: &[Json], source: Value) -> Result<(), String> {
        for effect in effects {
            let effect_key = or(effect.get("effectKey"), "").to_js_string();
            let effect_key = whmm_flows::js_coerce::js_trim(&effect_key);
            if effect_key.is_empty() || !self.seen.insert(format!("{}|{effect_key}", text(technology))) {
                continue;
            }
            let source_row = source.and_then(|source| lookup(&view.effect_rows, Some(source))).and_then(|r| r.get(effect_key));
            let scope = source_row
                .and_then(|r| r.get("effect_scope"))
                .filter(|s| s.is_truthy())
                .or_else(|| view.effect_scopes.get(effect_key).filter(|s| s.is_truthy()))
                .cloned()
                .unwrap_or_else(|| Json::from("default"));
            if scope.as_str() == Some("default") {
                self.default_scope_count += 1;
            }
            let mut row = copy(source_row);
            set(&mut row, "technology", technology);
            row.insert("effect", Json::from(effect_key));
            row.insert("effect_scope", scope);
            row.insert("value", or(effect.get("value"), ""));
            self.rows.push(row);
        }
        Ok(())
    }

    fn warning(&self) -> Option<String> {
        let count = self.default_scope_count;
        (count > 0).then(|| {
            let s = if count == 1 { "" } else { "s" };
            format!("{count} technology effect row{s} used fallback effect_scope 'default'.")
        })
    }
}

/// The node columns a new or cloned node row takes from the payload.
fn node_columns(row: &mut Row, node: &Json) -> Result<(), String> {
    for (column, key) in [
        ("tier", "tier"),
        ("indent", "indent"),
        ("required_parents", "requiredParents"),
        ("pixel_offset_x", "pixelOffsetX"),
        ("pixel_offset_y", "pixelOffsetY"),
        ("research_points_required", "researchPointsRequired"),
    ] {
        row.insert(column, Json::from(to_string(node.get(key))?));
    }
    row.insert("campaign_key", or(node.get("campaignKey"), ""));
    row.insert("faction_key", or(node.get("factionKey"), ""));
    Ok(())
}

fn link_columns(row: &mut Row, link: &Json) -> Result<(), String> {
    for (column, key) in [
        ("parent_link_position", "parentLinkPosition"),
        ("child_link_position", "childLinkPosition"),
        ("parent_link_position_offset", "parentLinkPositionOffset"),
        ("child_link_position_offset", "childLinkPositionOffset"),
        ("initial_descent_tiers", "initialDescentTiers"),
    ] {
        row.insert(column, Json::from(to_string(link.get(key))?));
    }
    row.insert("visible_in_ui", Json::from(if truthy(link.get("visibleInUi")) { "1" } else { "0" }));
    Ok(())
}

/// `parseOptionalNumber(value, 0).toString()`.
fn comparable_number(value: Value) -> String {
    let text = match value {
        None | Some(Json::Null) => return "0".into(),
        Some(value) => value.to_js_string(),
    };
    let number = if whmm_flows::js_coerce::js_trim(&text).is_empty() { 0.0 } else { whmm_flows::js_coerce::parse_int10(&text) };
    whmm_core::js::number_to_string(if number.is_finite() { number } else { 0.0 })
}

/// `parseOptionalBool(value, false)`.
fn comparable_bool(value: Value) -> bool {
    let text = match value {
        None | Some(Json::Null) => return false,
        Some(value) => value.to_js_string(),
    };
    let text = whmm_flows::js_coerce::js_trim(&text).to_lowercase();
    text == "true" || text == "1"
}

/// `(value || "").trim()`.
fn comparable(value: Value) -> Result<String, String> {
    if !truthy(value) {
        return Ok(String::new());
    }
    trimmed(value).map(str::to_owned)
}

fn effects_signature(effects: Value) -> Result<Vec<(String, String)>, String> {
    let mut list = Vec::new();
    for effect in array_or_empty(effects, "map")? {
        let key = comparable(effect.get("effectKey"))?;
        if !key.is_empty() {
            list.push((key, comparable(effect.get("value"))?));
        }
    }
    list.sort();
    Ok(list)
}

/// `[...new Set(nodeKeys)].sort()` of every tab.
fn normalized_tabs(tabs: Value) -> Result<Vec<(String, Vec<String>)>, String> {
    let mut out = Vec::new();
    for (tab, nodes) in tabs.and_then(Json::as_obj).into_iter().flat_map(JsonObject::iter) {
        let mut seen = HashSet::new();
        let mut keys: Vec<(String, String)> = array(Some(nodes), "nodeKeys")?
            .iter()
            .filter(|key| seen.insert(id(Some(key))))
            .map(|key| (key.to_js_string(), id(Some(key))))
            .collect();
        keys.sort_by(|a, b| whmm_core::js::cmp_utf16(&a.0, &b.0));
        out.push((tab.clone(), keys.into_iter().map(|(_, id)| id).collect()));
    }
    out.sort_by(|a: &(String, Vec<String>), b| a.0.cmp(&b.0));
    Ok(out)
}

struct Remapped<'a> {
    source: &'a Json,
    /// The source node with the generated keys.
    node: Json,
}

fn save_tree(ctx: &CommandContext, save: &SaveContext, data: &Json, view: View, now_ms: f64) -> Result<SaveResult, String> {
    if opt_trimmed(data.get("packName"))?.is_none_or(str::is_empty) {
        return Ok(SaveResult::failed("Pack name is required"));
    }
    let prefix = save.prefix.as_str();
    let timestamp = whmm_core::js::number_to_string(now_ms);
    let source_set_key = data.get("setKey");
    let target_set = match opt_trimmed(data.get("technologyNodeSetOverride"))?.filter(|o| !o.is_empty()) {
        Some(template) => Some(Json::from(resolve(template, prefix, &text(source_set_key), "", "", &timestamp))),
        None => source_set_key.cloned(),
    };
    if trimmed(target_set.as_ref())?.is_empty() {
        return Ok(SaveResult::failed("Technology node set is required"));
    }
    let target_set_key = text(target_set.as_ref());
    let clone_set = target_set.as_ref() != source_set_key;
    // a string: `trimmed` has refused anything else
    let target_set = target_set.unwrap_or(Json::Null);
    let source_set = view.sets.get(&text(source_set_key));
    let write_set = clone_set || source_set.is_none();
    let clone_technologies = truthy(data.get("cloneTechnologies"));
    let node_key_template = trimmed_or(data.get("nodeKeyTemplate"), "${prefix}_tech_node_${nodeSet}_${row}_${column}")?;
    let technology_key_template = trimmed_or(data.get("technologyKeyTemplate"), "${prefix}_tech_${nodeSet}_${row}_${column}")?;
    let mut tables = GeneratedTables::open(ctx, save)?;
    let file = resolve(
        trimmed_or(data.get("tableNameOverride"), "${prefix}_${nodeSet}_${timestamp}")?,
        prefix,
        &target_set_key,
        "",
        "",
        &timestamp,
    );

    // the last node of a key wins, at the place of the first
    let mut order: Vec<&Json> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for node in array(data.get("nodes"), "nodes")? {
        if node.get("setKey") != source_set_key {
            continue;
        }
        match at.get(&id(node.get("nodeKey"))) {
            Some(&index) => order[index] = node,
            None => {
                at.insert(id(node.get("nodeKey")), order.len());
                order.push(node);
            }
        }
    }
    if order.is_empty() {
        return Ok(SaveResult::failed("No technology nodes provided"));
    }

    let mut key_remap: HashMap<String, Json> = HashMap::new();
    let mut remapped: Vec<Remapped> = Vec::new();
    for source in order {
        let (row, column) = (to_string(source.get("indent"))?, to_string(source.get("tier"))?);
        let generate = |template: &str| resolve(template, prefix, &target_set_key, &row, &column, "");
        let mut node = copy(Some(source));
        if clone_set {
            node.insert("nodeKey", Json::from(scoped(generate(node_key_template), source)?));
        }
        if clone_technologies {
            node.insert("technologyKey", Json::from(scoped(generate(technology_key_template), source)?));
        }
        node.insert("setKey", target_set.clone());
        match node.get("nodeKey") {
            Some(key) => key_remap.insert(id(source.get("nodeKey")), key.clone()),
            None => key_remap.remove(&id(source.get("nodeKey"))),
        };
        remapped.push(Remapped { source, node: Json::Obj(node) });
    }

    let technology_row = |key: Value| lookup(&view.technology_rows, key).filter(|r| r.is_truthy());
    let mut seen_nodes = HashSet::new();
    let mut seen_technologies = HashSet::new();
    let mut definitions: HashMap<String, String> = HashMap::new();
    for Remapped { node, .. } in &remapped {
        let node_key = node.get("nodeKey");
        if !seen_nodes.insert(id(node_key)) {
            return Ok(SaveResult::failed(format!("Generated duplicate technology node key: {}", text(node_key))));
        }
        if clone_set && truthy(lookup(&view.node_rows, node_key)) {
            return Ok(SaveResult::failed(format!("Generated technology node key already exists: {}", text(node_key))));
        }
        let technology_key = node.get("technologyKey");
        if clone_technologies {
            if !seen_technologies.insert(id(technology_key)) {
                return Ok(SaveResult::failed(format!("Generated duplicate technology key: {}", text(technology_key))));
            }
            if technology_row(technology_key).is_some() {
                return Ok(SaveResult::failed(format!("Generated technology key already exists: {}", text(technology_key))));
            }
        }
        if technology_row(technology_key).is_none() {
            let display_name = node.get("displayName").filter(|n| n.is_truthy()).or(technology_key);
            let definition = definition(node, display_name)?;
            if definitions.insert(id(technology_key), definition.clone()).is_some_and(|previous| previous != definition) {
                return Ok(SaveResult::failed(format!(
                    "Duplicate custom technology key has conflicting definitions: {}",
                    text(technology_key)
                )));
            }
        }
    }

    let tabs = data.get("uiTabToNodes").filter(|t| t.is_truthy());
    let tab_entries = || tabs.and_then(Json::as_obj).into_iter().flat_map(JsonObject::iter);
    let mut write_mappings = clone_set || remapped.iter().any(|r| r.source.get("nodeKey") != r.node.get("nodeKey"));
    if !write_mappings {
        for (_, keys) in tab_entries() {
            write_mappings |= array(Some(keys), "some")?.iter().any(|key| !truthy(lookup(&view.node_rows, Some(key))));
        }
    }
    let write_mappings = write_mappings || normalized_tabs(tabs)? != normalized_tabs(Some(&view.ui_tab_to_nodes))?;

    let mut group_keys: Vec<Json> = Vec::new();
    let mut seen_groups = HashSet::new();
    let mut add_group = |group: Value| {
        if seen_groups.insert(id(group)) {
            group_keys.push(group.cloned().unwrap_or(Json::Null));
        }
    };
    for Remapped { node, .. } in &remapped {
        let group = node.get("optionalUiGroup");
        if truthy(group) && !trimmed(group)?.is_empty() {
            add_group(group);
        }
    }
    let bounds = array_or_empty(data.get("uiGroupBounds"), "uiGroupBounds")?;
    if write_mappings {
        for bound in bounds {
            add_group(bound.get("groupKey"));
        }
    }
    let mut sorted_groups = group_keys.clone();
    sorted_groups.sort_by(|a, b| collation::compare(&a.to_js_string(), &b.to_js_string()));
    let group_names: Vec<Json> = sorted_groups
        .iter()
        .enumerate()
        .map(|(index, group)| {
            if clone_set {
                Json::from(format!("{prefix}_{target_set_key}_{}", index + 1))
            } else {
                group.clone()
            }
        })
        .collect();
    let group_remap: HashMap<String, &Json> = sorted_groups.iter().map(|g| id(Some(g))).zip(&group_names).collect();
    let renamed_group = |group: Value| group_remap.get(&id(group)).copied();

    if write_set {
        let mut row = copy(lookup(&view.set_rows, source_set_key));
        row.insert("key", target_set.clone());
        for (column, field) in [
            ("campaign_key", "campaignKey"),
            ("faction_key", "factionKey"),
            ("culture", "culture"),
            ("subculture", "subculture"),
            ("technology_category", "technologyCategory"),
            ("localised_name", "localizedName"),
            ("localized_name", "localizedName"),
            ("tooltip_string", "tooltipString"),
        ] {
            row.insert(column, or(source_set.and_then(|s| s.get(field)), ""));
        }
        tables.add("technology_node_sets_tables", &file, &[row])?;
    }

    let mut node_rows = Vec::new();
    for Remapped { source, node } in &remapped {
        let mut row = copy(lookup(&view.node_rows, source.get("nodeKey")));
        set(&mut row, "key", node.get("nodeKey"));
        set(&mut row, "technology_key", node.get("technologyKey"));
        row.insert("technology_node_set", target_set.clone());
        node_columns(&mut row, node)?;
        let group = node.get("optionalUiGroup");
        let group = group.filter(|g| g.is_truthy()).and_then(|g| renamed_group(Some(g))).cloned();
        row.insert("optional_ui_group", group.unwrap_or_else(|| Json::from("")));
        node_rows.push(row);
    }
    tables.add("technology_nodes_tables", &file, &node_rows)?;

    if !group_keys.is_empty() {
        let mut rows = Vec::new();
        // the schema is looked up even when no group is known
        for group_key in &group_keys {
            let Some(group) = lookup(&view.ui_groups, Some(group_key)).filter(|g| g.is_truthy()) else { continue };
            let mut row = Row::new();
            let key = renamed_group(group.get("key")).filter(|k| k.is_truthy()).or(group.get("key"));
            set(&mut row, "key", key);
            for (column, field) in [("colour_red", "colourRed"), ("colour_green", "colourGreen"), ("colour_blue", "colourBlue")] {
                row.insert(column, Json::from(to_string(group.get(field))?));
            }
            set(&mut row, "colour_hex", group.get("colourHex"));
            row.insert("optional_background_image", or(group.get("optionalBackgroundImage"), ""));
            row.insert("optional_display_name", or(group.get("optionalDisplayName"), ""));
            row.insert("optional_display_desctiption", or(group.get("optionalDisplayDescription"), ""));
            row.insert("optional_display_description", or(group.get("optionalDisplayDescription"), ""));
            rows.push(row);
        }
        tables.add("technology_ui_groups_tables", &file, &rows)?;
    }

    let new_key = |node_key: Value| key_remap.get(&id(node_key));
    if write_mappings {
        let mut rows = Vec::new();
        for (tab, keys) in tab_entries() {
            for key in array(Some(keys), "map")? {
                if let Some(node) = new_key(Some(key)).filter(|k| k.is_truthy()) {
                    rows.push(row([("tab", Json::from(tab.as_str())), ("node", node.clone())]));
                }
            }
        }
        tables.add("technology_ui_tabs_to_technology_nodes_junctions_tables", &file, &rows)?;

        let mut rows = Vec::new();
        for bound in bounds {
            let corner = |name: &str| new_key(bound.get(name)).filter(|k| k.is_truthy());
            let (Some(top_left), Some(bottom_right)) = (corner("topLeftNode"), corner("bottomRightNode")) else { continue };
            let group = bound.get("groupKey");
            let mut out = row([("top_left_node", top_left.clone()), ("bottom_right_node", bottom_right.clone())]);
            set(&mut out, "tech_ui_group", renamed_group(group).filter(|k| k.is_truthy()).or(group));
            for (column, name) in [
                ("optional_top_right_node", "optionalTopRightNode"),
                ("optional_bottom_left_node", "optionalBottomLeftNode"),
            ] {
                let node = Some(bound.get(name)).filter(|n| truthy(*n)).and_then(new_key).cloned();
                out.insert(column, node.unwrap_or_else(|| Json::from("")));
            }
            rows.push(out);
        }
        tables.add("technology_ui_groups_to_technology_nodes_junctions_tables", &file, &rows)?;
    }

    let final_keys: HashSet<String> = remapped.iter().map(|r| id(r.node.get("nodeKey"))).collect();
    // one link per generated pair: the last wins, at the place of the first
    let mut links: Vec<(String, Json, Json, &Json)> = Vec::new();
    let mut link_at: HashMap<String, usize> = HashMap::new();
    for link in array(data.get("links"), "links")? {
        let renamed = |end: &str| new_key(link.get(end)).filter(|k| k.is_truthy()).or(link.get(end));
        let (parent, child) = (renamed("parentKey"), renamed("childKey"));
        if !final_keys.contains(&id(parent)) || !final_keys.contains(&id(child)) {
            continue;
        }
        let source = format!("{}|{}", text(link.get("parentKey")), text(link.get("childKey")));
        let pair = format!("{}|{}", text(parent), text(child));
        let entry = (source, parent.cloned().unwrap_or(Json::Null), child.cloned().unwrap_or(Json::Null), link);
        match link_at.get(&pair) {
            Some(&index) => links[index] = entry,
            None => {
                link_at.insert(pair, links.len());
                links.push(entry);
            }
        }
    }
    let mut link_rows = Vec::new();
    for (source, parent, child, link) in links {
        let mut row = copy(view.link_rows.get(&source));
        row.insert("parent_key", parent);
        row.insert("child_key", child);
        link_columns(&mut row, link)?;
        link_rows.push(row);
    }
    tables.add("technology_node_links_tables", &file, &link_rows)?;

    // one entry per technology, from its first node
    let mut seen = HashSet::new();
    let technologies: Vec<&Remapped> = remapped.iter().filter(|r| seen.insert(id(r.node.get("technologyKey")))).collect();
    let loc = |name: &str, key: Value| view.locs.get(&format!("technologies_{name}_{}", text(key))).filter(|t| t.is_truthy());
    let mut columns = HashSet::new();
    for column in ["key", "research_points_required", "icon_name", "is_hidden", "building_level"] {
        if tables.has_column("technologies_tables", column)? {
            columns.insert(column);
        }
    }
    struct Entry<'a> {
        remapped: &'a Remapped<'a>,
        write_row: bool,
        write_effects: bool,
        write_loc: bool,
    }
    let mut entries = Vec::new();
    for item in technologies {
        let node = &item.node;
        let technology_key = node.get("technologyKey");
        let source_key = item.source.get("technologyKey");
        let original = technology_row(source_key);
        let original_field = |name: &str| original.and_then(|r| r.get(name));
        let points = Json::from(to_string(node.get("researchPointsRequired"))?);
        let icon = Json::from(icon_name(node.get("iconPath"))?);
        let hidden = flag(node.get("isHidden"));
        let level = building_level(node.get("buildingLevel"), original)?;
        let comparable_icon =
            |value: Value| -> Result<String, String> { Ok(strip_picture_extension(&comparable(value)?).to_lowercase()) };
        let changed = |column: &str| columns.contains(column);
        let basic_changed = original.is_none()
            || (changed("key") && comparable(original_field("key"))? != comparable(technology_key)?)
            || (changed("research_points_required")
                && comparable_number(original_field("research_points_required")) != comparable_number(Some(&points)))
            || (changed("icon_name") && comparable_icon(original_field("icon_name"))? != comparable_icon(Some(&icon))?)
            || (changed("is_hidden") && comparable_bool(original_field("is_hidden")) != comparable_bool(Some(&hidden)))
            || (changed("building_level") && comparable(original_field("building_level"))? != comparable(Some(&level))?);
        let loc_changed = technology_key != source_key
            || comparable(loc("onscreen_name", source_key).or(source_key))?
                != comparable(node.get("displayName").filter(|n| n.is_truthy()).or(technology_key))?
            || comparable(loc("short_description", source_key))? != comparable(node.get("shortDescription"))?
            || comparable(loc("long_description", source_key))? != comparable(node.get("longDescription"))?;
        let effects_changed = technology_key != source_key
            || effects_signature(lookup(&view.technology_to_effects, source_key))?
                != effects_signature(node.get("effects"))?;
        entries.push(Entry {
            remapped: item,
            write_row: clone_technologies || basic_changed,
            write_effects: clone_technologies || effects_changed || basic_changed,
            write_loc: clone_technologies || loc_changed,
        });
    }

    let mut unique = UniqueIndexes::new(view.used_unique_indexes.clone());
    let mut rows = Vec::new();
    for entry in entries.iter().filter(|e| e.write_row) {
        let node = &entry.remapped.node;
        let original = technology_row(entry.remapped.source.get("technologyKey"));
        let mut row = copy(original);
        set(&mut row, "key", node.get("technologyKey"));
        row.insert("research_points_required", Json::from(to_string(node.get("researchPointsRequired"))?));
        row.insert("icon_name", Json::from(icon_name(node.get("iconPath"))?));
        row.insert("is_hidden", flag(node.get("isHidden")));
        row.insert("building_level", building_level(node.get("buildingLevel"), original)?);
        match original {
            Some(original) if !clone_technologies => {
                row.insert("unique_index", or(original.get("unique_index"), ""));
            }
            _ => {
                row.insert("unique_index", unique.allocate());
            }
        }
        match original {
            Some(original) => set(&mut row, "is_military", original.get("is_military")),
            None => {
                row.insert("is_military", Json::from("true"));
            }
        }
        rows.push(row);
    }
    tables.add("technologies_tables", &file, &rows)?;

    let mut effects = EffectRows::default();
    for entry in entries.iter().filter(|e| e.write_effects) {
        let node = &entry.remapped.node;
        let list = array_or_empty(node.get("effects"), "effects")?;
        effects.push(&view, node.get("technologyKey"), list, entry.remapped.source.get("technologyKey"))?;
    }
    tables.add("technology_effects_junction_tables", &file, &effects.rows)?;

    let mut locs = JsonObject::new();
    for entry in entries.iter().filter(|e| e.write_loc) {
        let node = &entry.remapped.node;
        let technology_key = node.get("technologyKey");
        let key = text(technology_key);
        let name = node.get("displayName").filter(|n| n.is_truthy()).or(technology_key);
        locs.insert(format!("technologies_onscreen_name_{key}"), name.cloned().unwrap_or(Json::Null));
        for (field, column) in [("shortDescription", "short_description"), ("longDescription", "long_description")] {
            if node.get(field).is_some() {
                locs.insert(format!("technologies_{column}_{key}"), or(node.get(field), ""));
            }
        }
    }
    for group in &group_names {
        let group = group.to_js_string();
        locs.insert(format!("technology_ui_groups_optional_display_name_{group}"), Json::from(""));
        locs.insert(format!("technology_ui_groups_optional_display_desctiption_{group}"), Json::from(""));
    }
    let locs: Vec<(String, Json)> = locs.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    tables.add_loc(&file, LocHeader::RowCountTwice, &locs)?;
    if tables.files.is_empty() {
        return Ok(SaveResult::failed("No technology data to save"));
    }
    let (path, pack_name) = pack_target(data, &save.data_folder)?;
    write(ctx, &save.game, &path, tables)?;
    Ok(SaveResult { warning: effects.warning(), ..SaveResult::written(path, pack_name) })
}

/// The technology key an edit is about: the edited one, else the node's.
fn edited_technology_key(view: &View, edited: &Json) -> Result<String, String> {
    let row = lookup(&view.node_rows, edited.get("nodeKey"));
    let key = edited.get("technologyKey").filter(|k| k.is_truthy()).or(row.and_then(|r| r.get("technology_key")));
    Ok(trimmed(Some(&or(key, "")))?.to_owned())
}

fn save_changes(ctx: &CommandContext, save: &SaveContext, data: &Json, view: View, now_ms: f64) -> Result<SaveResult, String> {
    let timestamp = whmm_core::js::number_to_string(now_ms);
    let file = resolve(
        trimmed_or(data.get("tableNameOverride"), "${prefix}_${nodeSet}_${timestamp}")?,
        &save.prefix,
        &text(data.get("setKey")),
        "",
        "",
        &timestamp,
    );
    let (path, pack_name) = pack_target(data, &save.data_folder)?;
    let mut tables = GeneratedTables::open(ctx, save)?;
    let mut unique = UniqueIndexes::new(view.used_unique_indexes.clone());
    let technology_row = |key: &str| view.technology_rows.get(key).filter(|r| r.is_truthy());
    let technology_of = |key: Value| lookup(&view.technology_rows, key).filter(|r| r.is_truthy());

    let new_nodes = array_or_empty(data.get("newNodes"), "newNodes")?;
    let mut new_node_keys = HashSet::new();
    for node in new_nodes {
        let key = node.get("nodeKey");
        if !new_node_keys.insert(id(key)) {
            return Ok(SaveResult::failed(format!("Duplicate technology node key: {}", text(key))));
        }
        if truthy(lookup(&view.node_rows, key)) {
            return Ok(SaveResult::failed(format!("Technology node key already exists: {}", text(key))));
        }
    }
    let mut definitions: HashMap<String, String> = HashMap::new();
    for node in new_nodes {
        let key = node.get("technologyKey");
        if technology_of(key).is_some() {
            continue;
        }
        let definition = definition(node, node.get("displayName"))?;
        if definitions.insert(id(key), definition.clone()).is_some_and(|previous| previous != definition) {
            return Ok(SaveResult::failed(format!(
                "Duplicate custom technology key has conflicting definitions: {}",
                text(key)
            )));
        }
    }

    let edited = array_or_empty(data.get("editedNodes"), "editedNodes")?;
    let deleted_nodes = array_or_empty(data.get("deletedNodeKeys"), "deletedNodeKeys")?;
    let deleted_node_ids: HashSet<String> = deleted_nodes.iter().map(|k| id(Some(k))).collect();
    let changed_nodes = array(data.get("changedNodes"), "length")?;
    if !changed_nodes.is_empty() || !deleted_nodes.is_empty() || !edited.is_empty() {
        let mut rows = JsonObject::new();
        if !deleted_nodes.is_empty() {
            // a complete replacement: every original node but the deleted ones
            for (key, row) in view.node_rows.as_obj().into_iter().flat_map(JsonObject::iter) {
                if !deleted_node_ids.contains(&id(Some(&Json::from(key.as_str())))) {
                    rows.insert(key.as_str(), row.clone());
                }
            }
        }
        for node in changed_nodes {
            let key = node.get("nodeKey");
            if deleted_node_ids.contains(&id(key)) {
                continue;
            }
            let Some(original) = lookup(&view.node_rows, key) else { continue };
            let mut row = copy(Some(original));
            set(&mut row, "key", key);
            row.insert("tier", Json::from(to_string(node.get("tier"))?));
            row.insert("indent", Json::from(to_string(node.get("indent"))?));
            rows.insert(text(key), Json::Obj(row));
        }
        for node in edited {
            let key = node.get("nodeKey");
            if deleted_node_ids.contains(&id(key)) {
                continue;
            }
            let Some(existing) = rows.get(&text(key)).or(lookup(&view.node_rows, key)) else { continue };
            let mut row = copy(Some(existing));
            let technology = node.get("technologyKey");
            if technology.is_some() && !trimmed(technology)?.is_empty() {
                row.insert("technology_key", Json::from(trimmed(technology)?));
            }
            for (column, field) in [("research_points_required", "researchPointsRequired"), ("required_parents", "requiredParents")] {
                if node.get(field).is_some() {
                    row.insert(column, Json::from(to_string(node.get(field))?));
                }
            }
            for (column, field) in [("campaign_key", "campaignKey"), ("faction_key", "factionKey")] {
                if node.get(field).is_some() {
                    row.insert(column, nullish(node.get(field), Json::from("")));
                }
            }
            for (column, field) in [("pixel_offset_x", "pixelOffsetX"), ("pixel_offset_y", "pixelOffsetY")] {
                if node.get(field).is_some() {
                    row.insert(column, Json::from(to_string(node.get(field))?));
                }
            }
            rows.insert(text(key), Json::Obj(row));
        }
        let rows: Vec<Row> = rows.values().map(|row| copy(Some(row))).collect();
        tables.add("technology_nodes_tables", &file, &rows)?;
    }

    // edited nodes and hidden overrides share one technologies_tables file
    let hidden = array(data.get("hiddenTechnologies"), "length")?;
    if !edited.is_empty() || !hidden.is_empty() {
        let mut rows = JsonObject::new();
        let mut hidden_state: HashMap<String, Option<&Json>> = HashMap::new();
        for technology in hidden {
            let key = technology.get("technologyKey");
            let Some(original) = technology_of(key) else { continue };
            hidden_state.insert(id(key), technology.get("isHidden"));
            let mut row = copy(Some(original));
            set(&mut row, "key", key);
            let is_hidden = technology.get("isHidden");
            row.insert("is_hidden", flag(is_hidden));
            let level = if truthy(is_hidden) {
                Json::from(DEFAULT_BUILDING_LEVEL)
            } else {
                or(original.get("building_level"), "")
            };
            row.insert("building_level", level);
            rows.insert(text(key), Json::Obj(row));
        }
        for node in edited {
            let key = edited_technology_key(&view, node)?;
            if key.is_empty() {
                continue;
            }
            let node_row = lookup(&view.node_rows, node.get("nodeKey"));
            let original = technology_row(&key);
            let source_key = or(node_row.and_then(|r| r.get("technology_key")), "");
            let source_row = technology_of(Some(&source_key));
            let mut row = copy(rows.get(&key).or(original).or(source_row));
            row.insert("key", Json::from(key.as_str()));
            if node.get("researchPointsRequired").is_some() {
                row.insert("research_points_required", Json::from(to_string(node.get("researchPointsRequired"))?));
            }
            if node.get("isHidden").is_some() {
                row.insert("is_hidden", flag(node.get("isHidden")));
            }
            if node.get("iconPath").is_some() {
                let path = node.get("iconPath").filter(|p| p.is_truthy());
                row.insert("icon_name", Json::from(icon_name(path)?));
            }
            if node.get("buildingLevel").is_some() {
                row.insert("building_level", building_level(node.get("buildingLevel"), original.or(source_row))?);
            }
            if original.is_none() {
                if !truthy(row.get("unique_index")) {
                    let index = unique.allocate();
                    row.insert("unique_index", index);
                }
                let military = nullish(row.get("is_military"), Json::from("true"));
                row.insert("is_military", military);
            }
            let id = id(Some(&Json::from(key.as_str())));
            let state = match node.get("isHidden") {
                None | Some(Json::Null) => hidden_state.get(&id).copied().flatten(),
                value => value,
            };
            if state.is_some() {
                row.insert("is_hidden", flag(state));
                if truthy(state) {
                    row.insert("building_level", Json::from(DEFAULT_BUILDING_LEVEL));
                }
            }
            rows.insert(key, Json::Obj(row));
        }
        let rows: Vec<Row> = rows.values().map(|row| copy(Some(row))).collect();
        tables.add("technologies_tables", &file, &rows)?;
    }

    let deleted_links = array_or_empty(data.get("deletedLinkKeys"), "deletedLinkKeys")?;
    let changed_links = array(data.get("changedLinks"), "length")?;
    if !changed_links.is_empty() || !deleted_links.is_empty() {
        let deleted: HashSet<String> = deleted_links.iter().map(|k| id(Some(k))).collect();
        let is_deleted = |key: &str| deleted.contains(&id(Some(&Json::from(key))));
        let mut rows = JsonObject::new();
        if !deleted_links.is_empty() {
            for (key, row) in view.link_rows.as_obj().into_iter().flat_map(JsonObject::iter) {
                if !is_deleted(key) {
                    rows.insert(key.as_str(), row.clone());
                }
            }
        }
        for link in changed_links {
            let key = format!("{}|{}", text(link.get("parentKey")), text(link.get("childKey")));
            if is_deleted(&key) {
                continue;
            }
            let mut row = copy(view.link_rows.get(&key));
            set(&mut row, "parent_key", link.get("parentKey"));
            set(&mut row, "child_key", link.get("childKey"));
            link_columns(&mut row, link)?;
            rows.insert(key, Json::Obj(row));
        }
        let rows: Vec<Row> = rows.values().map(|row| copy(Some(row))).collect();
        tables.add("technology_node_links_tables", &file, &rows)?;
    }

    // a file of the same table that was already written keeps its name: the new rows get their own
    let new_file = |tables: &GeneratedTables, table: &str| {
        if tables.has_table(table) {
            format!("{file}_new")
        } else {
            file.clone()
        }
    };
    if !new_nodes.is_empty() {
        let mut rows = Vec::new();
        for node in new_nodes {
            let mut row = Row::new();
            set(&mut row, "key", node.get("nodeKey"));
            set(&mut row, "technology_key", node.get("technologyKey"));
            set(&mut row, "technology_node_set", node.get("setKey"));
            node_columns(&mut row, node)?;
            row.insert("optional_ui_group", or(node.get("optionalUiGroup"), ""));
            rows.push(row);
        }
        let name = new_file(&tables, "technology_nodes_tables");
        tables.add("technology_nodes_tables", &name, &rows)?;

        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for node in new_nodes {
            let key = node.get("technologyKey");
            if technology_of(key).is_some() || !seen.insert(id(key)) {
                continue;
            }
            let mut row = Row::new();
            set(&mut row, "key", key);
            row.insert("research_points_required", Json::from(to_string(node.get("researchPointsRequired"))?));
            row.insert("icon_name", Json::from(icon_name(node.get("iconPath"))?));
            row.insert("is_hidden", flag(node.get("isHidden")));
            row.insert("building_level", building_level(node.get("buildingLevel"), None)?);
            row.insert("unique_index", unique.allocate());
            row.insert("is_military", Json::from("true"));
            rows.push(row);
        }
        let name = new_file(&tables, "technologies_tables");
        tables.add("technologies_tables", &name, &rows)?;
    }

    if truthy(data.get("uiTabToNodes")) && !new_nodes.is_empty() {
        let mut rows = Vec::new();
        for (tab, keys) in data.get("uiTabToNodes").and_then(Json::as_obj).into_iter().flat_map(JsonObject::iter) {
            for key in array(Some(keys), "filter")? {
                if new_node_keys.contains(&id(Some(key))) {
                    rows.push(row([("tab", Json::from(tab.as_str())), ("node", key.clone())]));
                }
            }
        }
        tables.add("technology_ui_tabs_to_technology_nodes_junctions_tables", &file, &rows)?;
    }

    let mut effects = EffectRows::default();
    let effect_list = |node: &'_ Json| array_or_empty(node.get("effects"), "effects").map(<[Json]>::to_vec);
    for node in new_nodes {
        let key = node.get("technologyKey");
        if technology_of(key).is_none() {
            effects.push(&view, key, &effect_list(node)?, None)?;
        }
    }
    for node in edited {
        let key = edited_technology_key(&view, node)?;
        if key.is_empty() || technology_row(&key).is_some() {
            continue;
        }
        let source = lookup(&view.node_rows, node.get("nodeKey")).and_then(|r| r.get("technology_key"));
        effects.push(&view, Some(&Json::from(key)), &effect_list(node)?, source.filter(|s| s.is_truthy()))?;
    }
    tables.add("technology_effects_junction_tables", &file, &effects.rows)?;

    let mut locs: Vec<(String, Json)> = Vec::new();
    let names = [("displayName", "onscreen_name"), ("shortDescription", "short_description"), ("longDescription", "long_description")];
    for node in new_nodes {
        let key = node.get("technologyKey");
        if technology_of(key).is_some() {
            continue;
        }
        for (field, column) in names {
            if let Some(value) = node.get(field).filter(|v| v.is_truthy()) {
                locs.push((format!("technologies_{column}_{}", text(key)), value.clone()));
            }
        }
    }
    for node in edited {
        let key = edited_technology_key(&view, node)?;
        if key.is_empty() {
            continue;
        }
        for (field, column) in names {
            if let Some(value) = node.get(field) {
                let value = if field == "displayName" { value.clone() } else { or(Some(value), "") };
                locs.push((format!("technologies_{column}_{key}"), value));
            }
        }
    }
    tables.add_loc(&file, LocHeader::Version1, &locs)?;
    if tables.files.is_empty() {
        return Ok(SaveResult::failed("No technology changes detected"));
    }
    write(ctx, &save.game, &path, tables)?;
    Ok(SaveResult { warning: effects.warning(), ..SaveResult::written(path, pack_name) })
}

type Save = fn(&CommandContext, &SaveContext, &Json, View, f64) -> Result<SaveResult, String>;

async fn run(ctx: CommandContext, args: TechSaveArgs, label: &'static str, save: Save) -> Result<SaveResult, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let failed = |error: String| {
                log::error!("Failed to save {label}: {error}");
                SaveResult::failed(error)
            };
            let context = match save_context(&ctx) {
                Ok(context) => context,
                Err(error) => return Ok(failed(error)),
            };
            // a model that is gone rejects the command
            let view = read_view(&ctx, &args.signature)?;
            Ok(view
                .and_then(|view| {
                    let data = Json::parse(&args.data_json).map_err(|error| error.to_string())?;
                    save(&ctx, &context, &data, view, args.now_ms)
                })
                .unwrap_or_else(failed))
        })
        .await?
}

/// A whole technology node set, optionally cloned with its technologies.
#[specta::specta]
pub async fn tech_save_pack(ctx: CommandContext, args: TechSaveArgs) -> Result<SaveResult, CommandError> {
    run(ctx, args, "technology tree", save_tree).await
}

/// The edits of a technology node set.
#[specta::specta]
pub async fn tech_save_changes(ctx: CommandContext, args: TechSaveArgs) -> Result<SaveResult, CommandError> {
    run(ctx, args, "technology changes", save_changes).await
}

pub fn commands() -> Vec<Command> {
    collect_commands![tech_save_pack, tech_save_changes]
}
