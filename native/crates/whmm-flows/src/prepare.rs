//! `prepareFlow` (`src/launchFlows.ts`): turns a packaged flow plus the player's option values into the nodes,
//! connections and per-node configs the executor runs. Everything the TypeScript does is reproduced, including audit
//! B1 (a `$&` or `$$` in an option value is expanded by `String.replace`).
use crate::config::prepare_node_config;
use crate::js_coerce::{js_trim, replace_literal_with_pattern, to_number};
use crate::json::{Json, JsonObject};
use crate::model::{SerializedConnection, SerializedNode};

/// `flowOptionTextFields`.
const FLOW_OPTION_TEXT_FIELDS: [&str; 9] = [
    "textValue",
    "pattern",
    "beforeText",
    "afterText",
    "joinSeparator",
    "packName",
    "packedFileName",
    "filePath",
    "replacementXml",
];

/// `transformationOptionFields`.
const TRANSFORMATION_OPTION_FIELDS: [&str; 8] = [
    "rangeStart",
    "endNumber",
    "rangeIncrement",
    "prefix",
    "suffix",
    "filterValue",
    "conditionValue",
    "replaceValue",
];

/// `schemaAwareFlowNodeTypes`.
const SCHEMA_AWARE_NODE_TYPES: [&str; 16] = [
    "columnselectiondropdown",
    "tableselectiondropdown",
    "groupbycolumns",
    "filter",
    "referencelookup",
    "reversereferencelookup",
    "indextable",
    "lookup",
    "extracttable",
    "aggregatenested",
    "groupby",
    "generaterows",
    "generaterowsschema",
    "addnewcolumn",
    "deepclone",
    "onnx",
];

/// `PreparedFlow`.
#[derive(Clone, Debug)]
pub struct PreparedFlow {
    pub flow_file_name: String,
    pub nodes: Vec<SerializedNode>,
    pub connections: Vec<SerializedConnection>,
    pub node_configs: JsonObject,
}

fn file_name_of(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn strip_pack_suffix(name: &str) -> &str {
    let bytes = name.as_bytes();
    if bytes.len() >= 5 && name.is_char_boundary(bytes.len() - 5) && name[bytes.len() - 5..].eq_ignore_ascii_case(".pack") {
        &name[..bytes.len() - 5]
    } else {
        name
    }
}

/// `buildAutomaticFlowExecutionId`: `<packBase>_<flowBase>`, or the one that exists / the shared one when equal.
pub fn build_automatic_flow_execution_id(pack_name: &str, flow_file_name: &str) -> String {
    let pack_base = strip_pack_suffix(file_name_of(pack_name));
    let flow_file = file_name_of(flow_file_name);
    // `.replace(/\.[^.]+$/, "")`: the last dot with at least one character after it.
    let without_extension = match flow_file.rfind('.') {
        Some(dot) if dot + 1 < flow_file.len() => &flow_file[..dot],
        _ => flow_file,
    };
    let flow_base = strip_pack_suffix(without_extension);
    if pack_base.is_empty() || whmm_core::js::lower(pack_base) == whmm_core::js::lower(flow_base) {
        return if flow_base.is_empty() { pack_base } else { flow_base }.to_string();
    }
    if flow_base.is_empty() {
        return pack_base.to_string();
    }
    format!("{pack_base}_{flow_base}")
}

struct OptionReplacement {
    placeholder: String,
    replacement: String,
}

fn apply_replacements(value: &str, replacements: &[OptionReplacement]) -> String {
    let mut modified = value.to_string();
    for replacement in replacements {
        if !modified.contains(&replacement.placeholder) {
            continue;
        }
        modified = replace_literal_with_pattern(&modified, &replacement.placeholder, &replacement.replacement);
    }
    modified
}

/// The option with this id, and the value to use: the player's when set, else the option's own.
struct OptionLookup<'a> {
    options: &'a [Json],
    option_values: Option<&'a JsonObject>,
}

impl<'a> OptionLookup<'a> {
    fn find(&self, id: &str) -> Option<&'a Json> {
        self.options.iter().find(|option| option.get("id").and_then(Json::as_str) == Some(id))
    }
    fn user_value(&self, id: &str) -> Option<&'a Json> {
        self.option_values.and_then(|values| values.get(id))
    }
    /// `userValue !== undefined ? userValue : option.value`.
    fn effective_value(&self, option: &'a Json) -> Option<&'a Json> {
        let id = option.get("id").and_then(Json::as_str).unwrap_or("");
        self.user_value(id).or_else(|| option.get("value"))
    }
}

/// `String(value)` of an option value (`undefined` included).
fn js_string_of(value: Option<&Json>) -> String {
    value.map_or_else(|| "undefined".to_string(), Json::to_js_string)
}

/// `resolveRadioChoiceId`.
fn resolve_radio_choice_id(option: &Json, user_value: Option<&Json>) -> String {
    let empty = Vec::new();
    let choices = option.get("choices").and_then(Json::as_arr).unwrap_or(&empty);
    let selected = match user_value {
        Some(Json::Str(text)) => Some(Json::Str(text.clone())),
        _ => option.get("value").cloned(),
    };
    if let Some(Json::Str(selected)) = &selected {
        if choices.iter().any(|choice| choice.get("id").and_then(Json::as_str) == Some(selected)) {
            return selected.clone();
        }
    }
    match choices.first().and_then(|choice| choice.get("id")) {
        Some(Json::Null) | None => String::new(),
        Some(id) => id.to_js_string(),
    }
}

/// `splitMultilineOptionValue`.
pub(crate) fn split_multiline_option_value(value: &str) -> Vec<Json> {
    value
        .split('\n')
        .map(|line| js_trim(line.strip_suffix('\r').unwrap_or(line)))
        .filter(|line| !line.is_empty())
        .map(|line| Json::Str(line.to_string()))
        .collect()
}

/// A nested string field: `value = record[field]; if string and non-empty: record[field] = replace(value)` (only when
/// it changed; a no-op write is the same JSON either way). Returns whether it changed.
fn replace_string_field(record: &mut JsonObject, field: &str, replace: &dyn Fn(&str) -> String) -> bool {
    let Some(Json::Str(value)) = record.get(field) else { return false };
    if value.is_empty() {
        return false;
    }
    let next = replace(value);
    if next == *value {
        return false;
    }
    record.insert(field, Json::Str(next));
    true
}

fn for_each_object(value: Option<&mut Json>, mut visit: impl FnMut(&mut JsonObject)) {
    if let Some(Json::Arr(items)) = value {
        for item in items {
            if let Json::Obj(object) = item {
                visit(object);
            }
        }
    }
}

/// `substituteDeepCloneOptionValues`.
fn substitute_deep_clone(data: &mut JsonObject, replace: &dyn Fn(&str) -> String) {
    let replace_overrides = |overrides: Option<&mut Json>| {
        for_each_object(overrides, |override_| {
            replace_string_field(override_, "value", replace);
        });
    };
    replace_overrides(data.get_mut("columnOverrides"));
    if let Some(Json::Arr(axes)) = data.get_mut("variantAxes") {
        for axis in axes {
            let Json::Obj(axis) = axis else { continue };
            for field in ["rangeStart", "rangeEnd", "rangeStep", "rangeSuffix"] {
                replace_string_field(axis, field, replace);
            }
            replace_overrides(axis.get_mut("rangeOverrides"));
            if let Some(Json::Arr(values)) = axis.get_mut("values") {
                for axis_value in values {
                    if let Json::Obj(axis_value) = axis_value {
                        replace_overrides(axis_value.get_mut("overrides"));
                    }
                }
            }
        }
    }
}

/// `substituteFilterOptionValues`.
fn substitute_filter(data: &mut JsonObject, replace: &dyn Fn(&str) -> String) {
    for_each_object(data.get_mut("filters"), |row| {
        if replace_string_field(row, "value", replace) {
            let resolved_empty = row.get("value").and_then(Json::as_str).is_some_and(|value| js_trim(value).is_empty());
            if resolved_empty {
                row.insert("flowOptionResolvedEmpty", Json::Bool(true));
            } else {
                row.remove("flowOptionResolvedEmpty");
            }
        }
    });
}

/// `substituteLocRuleValues`.
fn substitute_loc_rules(data: &mut JsonObject, replace: &dyn Fn(&str) -> String) {
    for_each_object(data.get_mut("locRules"), |rule| {
        for field in ["keyPrefix", "find", "replaceWith", "prepend", "append"] {
            replace_string_field(rule, field, replace);
        }
    });
}

/// `substituteTextFileRuleValues`.
fn substitute_text_file_rules(data: &mut JsonObject, replace: &dyn Fn(&str) -> String) {
    for_each_object(data.get_mut("textFileRules"), |rule| {
        for field in ["target", "selector", "selectorEnd", "attributeName", "value", "skipIfContains"] {
            replace_string_field(rule, field, replace);
        }
        for_each_object(rule.get_mut("skipConditions"), |condition| {
            replace_string_field(condition, "value", replace);
        });
    });
}

/// `substituteEditXmlOptionValues`.
fn substitute_edit_xml(data: &mut JsonObject, replace: &dyn Fn(&str) -> String) {
    for_each_object(data.get_mut("locatorSteps"), |step| {
        replace_string_field(step, "elementName", replace);
        for_each_object(step.get_mut("attributes"), |attribute| {
            replace_string_field(attribute, "name", replace);
            replace_string_field(attribute, "value", replace);
        });
    });
    for_each_object(data.get_mut("attributeEdits"), |edit| {
        for field in ["name", "match", "newValue"] {
            replace_string_field(edit, field, replace);
        }
    });
}

/// The flow as stored in the pack: what `prepareFlow` reads of `SerializedNodeGraph`.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct FlowData {
    pub nodes: Vec<SerializedNode>,
    pub connections: Vec<SerializedConnection>,
    pub options: Option<Vec<Json>>,
}

/// `prepareFlow(flowFileName, flowData, packName, flowOptions, isDebug)`. `schema` is
/// `DBNameToDBVersions[appData.currentGame]`.
pub fn prepare_flow(
    flow_file_name: &str,
    flow_data: &FlowData,
    pack_name: &str,
    option_values: Option<&JsonObject>,
    schema: &Json,
) -> PreparedFlow {
    let mut nodes = flow_data.nodes.clone();
    let connections = flow_data.connections.clone();
    let flow_execution_id = build_automatic_flow_execution_id(pack_name, flow_file_name);
    let options: &[Json] = flow_data.options.as_deref().unwrap_or(&[]);
    let lookup = OptionLookup { options, option_values };
    let replacements: Vec<OptionReplacement> = options
        .iter()
        .map(|option| {
            let id = option.get("id").map_or_else(|| "undefined".to_string(), Json::to_js_string);
            OptionReplacement { placeholder: format!("{{{{{id}}}}}"), replacement: js_string_of(lookup.effective_value(option)) }
        })
        .collect();
    let has_replacements = !replacements.is_empty();
    let replace = |value: &str| apply_replacements(value, &replacements);
    let mut node_configs = JsonObject::new();

    for node in &mut nodes {
        let node_type = node.node_type.clone();
        let data = node.data_mut();
        if has_replacements {
            for field in FLOW_OPTION_TEXT_FIELDS {
                replace_string_field(data, field, &replace);
            }
            match node_type.as_str() {
                "filter" => substitute_filter(data, &replace),
                "editloctext" => substitute_loc_rules(data, &replace),
                "edittextfile" => substitute_text_file_rules(data, &replace),
                "editxmlfile" => substitute_edit_xml(data, &replace),
                "deepclone" => substitute_deep_clone(data, &replace),
                _ => {}
            }
            // The manual run substitutes into transformation fields too; without this the same flow behaves
            // differently at game start.
            for_each_object(data.get_mut("transformations"), |transformation| {
                for field in TRANSFORMATION_OPTION_FIELDS {
                    replace_string_field(transformation, field, &replace);
                }
            });
        }

        // Same resolution as the manual run, but against the values the end user actually set.
        if node_type == "conditionalbranch" {
            let selected_option = match data.get("selectedFlowOptionId") {
                Some(Json::Str(id)) => lookup.find(id),
                _ => None,
            };
            let user_value =
                selected_option.and_then(|option| lookup.user_value(option.get("id").and_then(Json::as_str).unwrap_or("")));
            let effective = user_value.or_else(|| selected_option.and_then(|option| option.get("value")));
            let option_type = selected_option.and_then(|option| option.get("type")).and_then(Json::as_str);
            let is_radio = option_type == Some("radio");
            data.insert("flowOptionChecked", Json::Bool(option_type == Some("checkbox") && matches!(effective, Some(Json::Bool(true)))));
            data.insert("flowOptionKind", Json::Str(if is_radio { "radio" } else { "checkbox" }.into()));
            if is_radio {
                // `selectedOption.choices`: an option without choices leaves the field undefined.
                match selected_option.and_then(|option| option.get("choices")) {
                    Some(choices) => {
                        data.insert("flowOptionChoices", choices.clone());
                    }
                    None => {
                        data.remove("flowOptionChoices");
                    }
                }
            } else {
                data.insert("flowOptionChoices", Json::Arr(Vec::new()));
            }
            data.insert(
                "flowOptionChoiceId",
                Json::Str(match selected_option {
                    Some(option) if is_radio => resolve_radio_choice_id(option, user_value),
                    _ => String::new(),
                }),
            );
        }
        if matches!(data.get("useCurrentPack"), Some(Json::Bool(true))) {
            match node_type.as_str() {
                "packfilesdropdown" | "removepacksource" => {
                    data.insert("selectedPack", Json::Str(pack_name.to_string()));
                }
                "packedfiles" => {
                    data.insert("textValue", Json::Str(pack_name.to_string()));
                }
                _ => {}
            }
        }
        if node_type == "savechanges" {
            data.insert("flowExecutionId", Json::Str(flow_execution_id.clone()));
        }
        if node_type == "nativepatch" {
            let mut scalar_values = match data.get("scalarValues") {
                Some(value) if value.is_truthy() => value.as_obj().cloned().unwrap_or_default(),
                _ => JsonObject::new(),
            };
            let bindings = match data.get("scalarOptionBindings") {
                Some(Json::Obj(bindings)) => bindings.clone(),
                _ => JsonObject::new(),
            };
            for (input_id, option_id) in bindings.iter() {
                let option_id = option_id.to_js_string();
                let Some(option) = lookup.find(&option_id) else { continue };
                let value = lookup.effective_value(option);
                let is_multiline = option.get("type").and_then(Json::as_str) == Some("multiline");
                match value {
                    Some(value) if is_multiline => {
                        scalar_values.insert(input_id.clone(), Json::Arr(split_multiline_option_value(&value.to_js_string())));
                    }
                    None if is_multiline => {
                        scalar_values.insert(input_id.clone(), Json::Arr(split_multiline_option_value("undefined")));
                    }
                    Some(value) => {
                        scalar_values.insert(input_id.clone(), value.clone());
                    }
                    // `scalarValues[input] = undefined` leaves no key once the graph is JSON.
                    None => {
                        scalar_values.remove(input_id);
                    }
                }
            }
            data.insert("scalarValues", Json::Obj(scalar_values));
        }
        if node_type == "onnx" {
            let resolve_numeric_option = |option_id: &str| -> f64 {
                let Some(option) = lookup.find(option_id) else { return f64::NAN };
                let numeric = to_number(lookup.effective_value(option));
                if numeric.is_finite() {
                    numeric
                } else {
                    f64::NAN
                }
            };
            let strength_option_id =
                data.get("strengthOptionId").filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_default();
            if !strength_option_id.is_empty() {
                data.insert("strength", Json::Num(resolve_numeric_option(&strength_option_id)));
            }
            let mut output_bindings = match data.get("outputBindings") {
                Some(value) if value.is_truthy() => value.as_obj().cloned().unwrap_or_default(),
                _ => JsonObject::new(),
            };
            let model_keys: Vec<String> = output_bindings.keys().cloned().collect();
            for model_key in model_keys {
                let Some(Json::Obj(binding)) = output_bindings.get(&model_key) else { continue };
                let Some(Json::Str(option_id)) = binding.get("strengthOptionId") else { continue };
                if option_id.is_empty() {
                    continue;
                }
                let mut next = binding.clone();
                next.insert("strength", Json::Num(resolve_numeric_option(option_id)));
                output_bindings.insert(model_key, Json::Obj(next));
            }
            data.insert("outputBindings", Json::Obj(output_bindings));
        }
        if node_type == "edittextfile" {
            // Runtime-only: lets the node omit the pack which owns this flow from PackFiles resolution.
            data.insert("flowSourcePack", Json::Str(pack_name.to_string()));
        }
        if SCHEMA_AWARE_NODE_TYPES.contains(&node_type.as_str()) {
            let missing = match data.get("DBNameToDBVersions") {
                None => true,
                Some(existing) if !existing.is_truthy() => true,
                Some(Json::Obj(object)) => object.is_empty(),
                Some(Json::Arr(items)) => items.is_empty(),
                Some(_) => false,
            };
            if missing {
                data.insert("DBNameToDBVersions", schema.clone());
            }
        }
        if let Some(config) = prepare_node_config(node) {
            node_configs.insert(node.id.clone(), config);
        }
    }

    PreparedFlow { flow_file_name: flow_file_name.to_string(), nodes, connections, node_configs }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(text: &str) -> FlowData {
        let json = Json::parse(text).unwrap();
        let list = |key: &str| json.get(key).and_then(Json::as_arr).cloned().unwrap_or_default();
        FlowData {
            nodes: list("nodes").into_iter().map(|node| SerializedNode::new(node.as_obj().unwrap().clone())).collect(),
            connections: Vec::new(),
            options: json.get("options").and_then(Json::as_arr).cloned(),
        }
    }

    fn values(text: &str) -> JsonObject {
        Json::parse(text).unwrap().as_obj().unwrap().clone()
    }

    #[test]
    fn automatic_flow_execution_ids() {
        for (pack, flow, expected) in [
            ("override_mod.pack", "whmmflows\\prepare_flow.json", "override_mod_prepare_flow"),
            ("C:\\mods\\Same.PACK", "same.json", "same"),
            ("a.pack", "", "a"),
            ("", "flow.json", "flow"),
            ("a.pack", "dir/b.pack", "a_b"),
            ("a.pack", ".json", "a"),
            ("p", "x.y.z", "p_x.y"),
        ] {
            assert_eq!(build_automatic_flow_execution_id(pack, flow), expected, "{pack} {flow}");
        }
    }

    #[test]
    fn placeholders_use_the_players_value_over_the_default_and_expand_dollar_patterns() {
        let data = flow(
            r#"{"options":[{"id":"needle","type":"textbox","value":"default"},{"id":"out","type":"textbox","value":"o"}],
            "nodes":[
              {"id":"f","type":"filter","data":{"filters":[{"column":"k","value":"inf{{needle}}","operator":"AND"}]}},
              {"id":"s","type":"savechanges","data":{"packName":"{{out}}_{{needle}}"}}]}"#,
        );
        let prepared = prepare_flow("flow.json", &data, "m.pack", Some(&values(r#"{"needle":"a$&b$$"}"#)), &Json::Obj(JsonObject::new()));
        let filter = prepared.nodes[0].data_get("filters").unwrap().to_json_string();
        assert!(filter.contains(r#""value":"infa{{needle}}b$""#), "{filter}");
        assert_eq!(prepared.nodes[1].data_get("packName"), Some(&Json::Str("o_a{{needle}}b$".into())));
        assert_eq!(prepared.nodes[1].data_get("flowExecutionId"), Some(&Json::Str("m_flow".into())));
        // The savechanges config carries the substituted values; filter's the nested filters.
        assert_eq!(prepared.node_configs.get("s").unwrap().get("packName"), Some(&Json::Str("o_a{{needle}}b$".into())));
    }

    #[test]
    fn a_filter_value_that_resolves_to_blank_is_marked_and_a_later_value_clears_the_mark() {
        let data = flow(
            r#"{"options":[{"id":"x","type":"textbox","value":"  "}],
            "nodes":[{"id":"f","type":"filter","data":{"filters":[{"column":"k","value":"{{x}}"},{"column":"k","value":"a{{x}}","flowOptionResolvedEmpty":true}]}}]}"#,
        );
        let prepared = prepare_flow("f.json", &data, "m.pack", None, &Json::Null);
        let rows = prepared.nodes[0].data_get("filters").unwrap().as_arr().unwrap().clone();
        assert_eq!(rows[0].get("flowOptionResolvedEmpty"), Some(&Json::Bool(true)));
        assert_eq!(rows[1].get("flowOptionResolvedEmpty"), None);
    }

    #[test]
    fn use_current_pack_conditional_branch_and_schema_defaults() {
        let data = flow(
            r#"{"options":[
              {"id":"c","type":"checkbox","value":false},
              {"id":"r","type":"radio","value":"two","choices":[{"id":"one","label":"1"},{"id":"two","label":"2"}]}],
            "nodes":[
              {"id":"p","type":"packfilesdropdown","data":{"useCurrentPack":true}},
              {"id":"t","type":"packedfiles","data":{"useCurrentPack":true,"textValue":"x"}},
              {"id":"b1","type":"conditionalbranch","data":{"selectedFlowOptionId":"c"}},
              {"id":"b2","type":"conditionalbranch","data":{"selectedFlowOptionId":"r"}},
              {"id":"b3","type":"conditionalbranch","data":{"selectedFlowOptionId":"gone"}},
              {"id":"tbl","type":"tableselectiondropdown","data":{"selectedTable":"a_tables","DBNameToDBVersions":{}}},
              {"id":"kept","type":"filter","data":{"DBNameToDBVersions":{"x":[]}}}]}"#,
        );
        let schema = Json::parse(r#"{"a_tables":[{"version":1}]}"#).unwrap();
        let prepared = prepare_flow("f.json", &data, "m.pack", Some(&values(r#"{"c":true,"r":"nope"}"#)), &schema);
        assert_eq!(prepared.nodes[0].data_get("selectedPack"), Some(&Json::Str("m.pack".into())));
        assert_eq!(prepared.nodes[1].data_get("textValue"), Some(&Json::Str("m.pack".into())));
        let branch = |index: usize, key: &str| prepared.nodes[index].data_get(key).cloned();
        assert_eq!(branch(2, "flowOptionChecked"), Some(Json::Bool(true)));
        assert_eq!(branch(2, "flowOptionKind"), Some(Json::Str("checkbox".into())));
        assert_eq!(branch(2, "flowOptionChoices"), Some(Json::Arr(vec![])));
        // A radio option whose stored choice no longer exists falls back to the first choice.
        assert_eq!(branch(3, "flowOptionKind"), Some(Json::Str("radio".into())));
        assert_eq!(branch(3, "flowOptionChoiceId"), Some(Json::Str("one".into())));
        assert_eq!(branch(3, "flowOptionChecked"), Some(Json::Bool(false)));
        // No such option: checkbox, unchecked, no choices.
        assert_eq!(branch(4, "flowOptionKind"), Some(Json::Str("checkbox".into())));
        assert_eq!(branch(4, "flowOptionChecked"), Some(Json::Bool(false)));
        assert_eq!(prepared.nodes[5].data_get("DBNameToDBVersions"), Some(&schema));
        assert_eq!(prepared.nodes[6].data_get("DBNameToDBVersions").unwrap().to_json_string(), r#"{"x":[]}"#);
    }

    #[test]
    fn native_patch_bindings_onnx_strength_and_text_file_source() {
        let data = flow(
            r#"{"options":[
              {"id":"lines","type":"multiline","value":" a \r\n\n b "},
              {"id":"n","type":"textbox","value":"2.5"},
              {"id":"bad","type":"textbox","value":"x"}],
            "nodes":[
              {"id":"np","type":"nativepatch","data":{"scalarValues":{"keep":1},"scalarOptionBindings":{"list":"lines","num":"n","missing":"nope"}}},
              {"id":"o","type":"onnx","data":{"strengthOptionId":"n","outputBindings":{"m1":{"strengthOptionId":"bad","x":1},"m2":{"strengthOptionId":""},"m3":5}}},
              {"id":"e","type":"edittextfile","data":{}}]}"#,
        );
        let prepared = prepare_flow("f.json", &data, "mod.pack", None, &Json::Null);
        assert_eq!(
            prepared.nodes[0].data_get("scalarValues").unwrap().to_json_string(),
            r#"{"keep":1,"list":["a","b"],"num":"2.5"}"#
        );
        assert_eq!(prepared.nodes[1].data_get("strength"), Some(&Json::Num(2.5)));
        let bindings = prepared.nodes[1].data_get("outputBindings").unwrap().to_json_string();
        // NaN is `null` once the graph is JSON.
        assert_eq!(bindings, r#"{"m1":{"strengthOptionId":"bad","x":1,"strength":null},"m2":{"strengthOptionId":""},"m3":5}"#);
        assert_eq!(prepared.nodes[2].data_get("flowSourcePack"), Some(&Json::Str("mod.pack".into())));
    }

    #[test]
    fn nested_rule_substitution_reaches_every_field_the_typescript_walks() {
        let data = flow(
            r#"{"options":[{"id":"v","type":"textbox","value":"VAL"}],
            "nodes":[
              {"id":"loc","type":"editloctext","data":{"locRules":[{"keyPrefix":"{{v}}","find":"f","replaceWith":"{{v}}x","prepend":"","append":"{{v}}"},5]}},
              {"id":"txt","type":"edittextfile","data":{"textFileRules":[{"target":"{{v}}","value":"{{v}}","skipConditions":[{"value":"{{v}}"},null]}]}},
              {"id":"xml","type":"editxmlfile","data":{"locatorSteps":[{"elementName":"{{v}}","attributes":[{"name":"{{v}}","value":"{{v}}"}]}],"attributeEdits":[{"name":"{{v}}","match":"{{v}}","newValue":"{{v}}"}]}},
              {"id":"dc","type":"deepclone","data":{"columnOverrides":[{"value":"{{v}}"}],"variantAxes":[{"rangeStart":"{{v}}","rangeOverrides":[{"value":"{{v}}"}],"values":[{"overrides":[{"value":"{{v}}"}]}]}]}},
              {"id":"gen","type":"generaterows","data":{"transformations":[{"prefix":"{{v}}","other":"{{v}}"},"x"]}}]}"#,
        );
        let prepared = prepare_flow("f.json", &data, "m.pack", None, &Json::Obj(JsonObject::new()));
        for node in &prepared.nodes {
            let text = Json::Obj(node.data().unwrap().clone()).to_json_string();
            if node.id == "gen" {
                assert_eq!(text, r#"{"transformations":[{"prefix":"VAL","other":"{{v}}"},"x"],"DBNameToDBVersions":{}}"#);
            } else {
                assert!(text.contains("VAL") && !text.contains("{{v}}"), "{}: {text}", node.id);
            }
        }
    }

    #[test]
    fn a_flow_without_options_is_left_alone_and_gets_configs() {
        let data = flow(r#"{"nodes":[{"id":"a","type":"packedfiles","data":{"textValue":"{{x}}"}},{"id":"b","type":"packedfiles","data":{}}]}"#);
        let prepared = prepare_flow("f.json", &data, "m.pack", None, &Json::Null);
        assert_eq!(prepared.nodes[0].data_get("textValue"), Some(&Json::Str("{{x}}".into())));
        assert_eq!(prepared.node_configs.get("a"), Some(&Json::Str("{{x}}".into())));
        assert_eq!(prepared.node_configs.get("b"), None);
    }
}
