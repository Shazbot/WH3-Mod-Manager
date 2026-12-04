//! Text and cleanup nodes: `textsurround`, `appendtext`, `textjoin`, `groupedcolumnstotext` and `removetables`
//! (`nodeExecutor.ts`). Hazards kept on purpose: the `$` replacement patterns of `String.replace` (audit B1) in
//! `groupedcolumnstotext`; a `Text` payload through `textsurround` comes out empty (`outputText` is never set for it);
//! `textjoin` and `groupedcolumnstotext` read `text` / `textLines` with JS truthiness and `Array#join` semantics;
//! `removetables` matches by lowercased bare table name and narrows its taint per kept entry.
use std::sync::Arc;

use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::replace_literal_with_pattern;
use crate::json::Json;
use crate::model::{FlowPayload, InputData, NodeResult};
use crate::nodes::{config_field, get_node_config, object_of};
use crate::taint::{select_entries, DataTaint, ResultTaint};
use whmm_core::js::lower;

/// The input as JSON (a typed table payload is its serialised object).
fn input_json(input: &InputData<FlowData>) -> Option<Json> {
    input.one().map(FlowPayload::to_node_data_json)
}

/// `!inputData`.
fn is_missing(input: &Option<Json>) -> bool {
    !input.as_ref().is_some_and(Json::is_truthy)
}

/// `value || fallback` of a config field, as text.
fn truthy_or(parsed: &Option<Json>, key: &str, fallback: &str) -> String {
    match config_field(parsed, key) {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => fallback.to_string(),
    }
}

/// `.replace(/\\n/g, "\n").replace(/\\t/g, "\t").replace(/\\r/g, "\r")`.
fn unescape(text: &str) -> String {
    text.replace("\\n", "\n").replace("\\t", "\t").replace("\\r", "\r")
}

fn type_of(value: &Json) -> &'static str {
    match value {
        Json::Null => "object",
        Json::Bool(_) => "boolean",
        Json::Num(_) => "number",
        Json::Str(_) => "string",
        Json::Arr(_) | Json::Obj(_) => "object",
    }
}

fn input_type(input: &Json) -> Option<String> {
    input.get("type").filter(|value| value.is_truthy()).map(Json::to_js_string)
}

fn map_strings(items: &[Json], wrap: &dyn Fn(&str) -> String) -> Json {
    Json::Arr(items.iter().map(|item| Json::Str(wrap(&item.to_js_string()))).collect())
}

/// `array.map(valueArray => valueArray.map(...))` over `textLines`; a non-array element is a TypeError.
fn map_lines(lines: &[Json], wrap: &dyn Fn(&str) -> String) -> Result<Json, String> {
    let mut out = Vec::new();
    for line in lines {
        match line {
            Json::Arr(values) => out.push(map_strings(values, wrap)),
            _ => return Err("valueArray.map is not a function".into()),
        }
    }
    Ok(Json::Arr(out))
}

fn optional_pairs(pairs: Vec<(&str, Option<Json>)>) -> Json {
    object_of(pairs.into_iter().filter_map(|(key, value)| value.map(|value| (key, value))).collect())
}

/// The GroupedText branch shared by `textsurround` and `appendtext`: only the selected half is rewritten.
fn grouped_text(input: &Json, selection_is_text: bool, wrap: &dyn Fn(&str) -> String) -> Result<(Option<Json>, Option<Json>), String> {
    let mut text = input.get("text").cloned();
    let mut lines = input.get("textLines").cloned();
    if selection_is_text {
        if let Some(Json::Arr(keys)) = input.get("text").filter(|value| value.is_truthy()) {
            text = Some(map_strings(keys, wrap));
        }
    } else if let Some(Json::Arr(items)) = input.get("textLines").filter(|value| value.is_truthy()) {
        lines = Some(map_lines(items, wrap)?);
    }
    Ok((text, lines))
}

/// `executeTextSurroundNode`.
pub fn text_surround(call: &NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let input = input_json(call.input);
    if is_missing(&input) {
        return NodeResult::failure("Invalid input: No input data provided");
    }
    let input = input.unwrap_or(Json::Null);
    let parsed = get_node_config(call.config, call.text_value);
    let (surround, selection) = if parsed.as_ref().is_some_and(Json::is_truthy) {
        (truthy_or(&parsed, "surroundText", ""), truthy_or(&parsed, "groupedTextSelection", "Text"))
    } else {
        (call.text_value.to_string(), "Text".to_string())
    };
    let parts: Vec<&str> = surround.split('|').collect();
    let non_empty = |text: &str| !text.is_empty();
    let prefix = unescape(parts.first().copied().filter(|p| non_empty(p)).unwrap_or(""));
    let suffix = unescape(
        parts.get(1).copied().filter(|p| non_empty(p)).or_else(|| parts.first().copied().filter(|p| non_empty(p))).unwrap_or(""),
    );
    let wrap = |value: &str| format!("{prefix}{value}{suffix}");
    let mut output_type = input_type(&input).unwrap_or_else(|| "Text".into());
    let (mut text, mut lines): (Option<Json>, Option<Json>) = (None, None);
    if input.get("type").and_then(Json::as_str) == Some("GroupedText") {
        match grouped_text(&input, selection == "Text", &wrap) {
            Ok((new_text, new_lines)) => (text, lines) = (new_text, new_lines),
            Err(message) => return NodeResult::failure(message),
        }
        output_type = "GroupedText".into();
    } else if let Json::Str(value) = &input {
        text = Some(Json::Str(wrap(value)));
    } else if let Json::Arr(items) = &input {
        lines = Some(map_strings(items, &wrap));
    }
    let group_count = input.get("groupCount").cloned();
    NodeResult::ok(Some(FlowData::Json(optional_pairs(vec![
        ("type", Some(Json::Str(output_type))),
        ("text", text),
        ("textLines", lines),
        ("groupCount", group_count),
    ]))))
}

/// `executeAppendTextNode`.
pub fn append_text(call: &NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let input = input_json(call.input);
    if is_missing(&input) {
        return NodeResult::failure("Invalid input: No input data provided");
    }
    let input = input.unwrap_or(Json::Null);
    let parsed = get_node_config(call.config, call.text_value);
    let (before, after, selection) = if parsed.as_ref().is_some_and(Json::is_truthy) {
        (truthy_or(&parsed, "beforeText", ""), truthy_or(&parsed, "afterText", ""), truthy_or(&parsed, "groupedTextSelection", "Text"))
    } else {
        (String::new(), String::new(), "Text".to_string())
    };
    let (before, after) = (unescape(&before), unescape(&after));
    let wrap = |value: &str| format!("{before}{value}{after}");
    let mut output_type = input_type(&input).unwrap_or_else(|| "Text".into());
    let text: Option<Json>;
    let mut lines: Option<Json> = None;
    let tag = input.get("type").and_then(Json::as_str);
    if tag == Some("GroupedText") {
        match grouped_text(&input, selection == "Text", &wrap) {
            Ok((new_text, new_lines)) => {
                text = new_text;
                lines = new_lines;
            }
            Err(message) => return NodeResult::failure(message),
        }
        output_type = "GroupedText".into();
    } else if let Json::Str(value) = &input {
        text = Some(Json::Str(wrap(value)));
    } else if let Json::Arr(items) = &input {
        text = Some(map_strings(items, &wrap));
        output_type = "Text Lines".into();
    } else if tag == Some("Text") {
        let value = input.get("text").map_or_else(|| "undefined".to_string(), Json::to_js_string);
        text = Some(Json::Str(wrap(&value)));
    } else if let (Some("Text Lines"), Some(Json::Arr(items))) = (tag, input.get("textLines")) {
        text = Some(map_strings(items, &wrap));
        output_type = "Text Lines".into();
    } else {
        let what = input_type(&input).unwrap_or_else(|| type_of(&input).to_string());
        return NodeResult::failure(format!("Unsupported input type: {what}"));
    }
    NodeResult::ok(Some(FlowData::Json(match output_type.as_str() {
        "GroupedText" => optional_pairs(vec![("type", Some("GroupedText".into())), ("text", text), ("textLines", lines)]),
        "Text Lines" => optional_pairs(vec![("type", Some("Text Lines".into())), ("textLines", text)]),
        _ => optional_pairs(vec![("type", Some("Text".into())), ("text", text)]),
    })))
}

/// `Array#join`: null and undefined (an absent element) are empty text.
fn join_items(items: &[Json], separator: &str) -> String {
    items
        .iter()
        .map(|item| if matches!(item, Json::Null) { String::new() } else { item.to_js_string() })
        .collect::<Vec<_>>()
        .join(separator)
}

/// `executeTextJoinNode`.
pub fn text_join(call: &NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let input = input_json(call.input);
    if is_missing(&input) {
        return NodeResult::failure("Invalid input: No input data provided");
    }
    let input = input.unwrap_or(Json::Null);
    let separator = unescape(if call.text_value.is_empty() { "\n" } else { call.text_value });
    let lines: Vec<Json> = if input.get("type").and_then(Json::as_str) == Some("GroupedText") {
        match (input.get("text").filter(|value| value.is_truthy()), input.get("textLines").filter(|value| value.is_truthy())) {
            (Some(Json::Arr(keys)), _) => keys.clone(),
            // `textLines.flat()`: one level.
            (_, Some(Json::Arr(groups))) => groups.iter().flat_map(|group| match group {
                Json::Arr(values) => values.clone(),
                other => vec![other.clone()],
            }).collect(),
            _ => return NodeResult::failure("GroupedText input does not contain text or textLines"),
        }
    } else if let Json::Arr(items) = &input {
        items.clone()
    } else {
        return NodeResult::failure("Invalid input: Expected Text Lines or GroupedText");
    };
    NodeResult::ok(Some(FlowData::Json(object_of(vec![("type", "Text".into()), ("text", Json::Str(join_items(&lines, &separator)))]))))
}

/// `executeGroupedColumnsToTextNode`.
pub fn grouped_columns_to_text(call: &NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let input = input_json(call.input);
    if is_missing(&input) {
        return NodeResult::failure("Invalid input: No input data provided");
    }
    let input = input.unwrap_or(Json::Null);
    if input.get("type").and_then(Json::as_str) != Some("GroupedText") {
        return NodeResult::failure("Invalid input: Expected GroupedText");
    }
    let parsed = get_node_config(call.config, call.text_value);
    let (pattern, separator) = if parsed.as_ref().is_some_and(Json::is_truthy) {
        (truthy_or(&parsed, "pattern", "{0}: {1}"), truthy_or(&parsed, "joinSeparator", "\n"))
    } else {
        (if call.text_value.is_empty() { "{0}: {1}".to_string() } else { call.text_value.to_string() }, "\n".to_string())
    };
    let separator = unescape(&separator);
    let keys: Vec<Json> = match input.get("text") {
        Some(Json::Arr(keys)) => keys.clone(),
        _ => Vec::new(),
    };
    let values: Vec<Json> = match input.get("textLines") {
        Some(Json::Arr(values)) => values.clone(),
        _ => Vec::new(),
    };
    if keys.len() != values.len() {
        return NodeResult::failure(format!("Mismatched keys and values arrays: {} keys, {} value arrays", keys.len(), values.len()));
    }
    let mut lines = Vec::new();
    for (key, group) in keys.iter().zip(&values) {
        let Json::Arr(group) = group else { return NodeResult::failure("values.join is not a function") };
        let joined = join_items(group, ", ");
        // `.replace(/\{0\}/g, key).replace(/\{1\}/g, valuesString)`: both replacements expand `$` patterns (audit B1).
        let first = replace_literal_with_pattern(&pattern, "{0}", &key.to_js_string());
        lines.push(replace_literal_with_pattern(&first, "{1}", &joined));
    }
    NodeResult::ok(Some(FlowData::Json(object_of(vec![("type", "Text".into()), ("text", Json::Str(lines.join(&separator)))]))))
}

/// `toBareTableName`: `name.replace(/^db\\/, "").replace(/\\.*$/, "")`.
pub(crate) fn bare_table_name(name: &str) -> String {
    let rest = name.strip_prefix("db\\").unwrap_or(name);
    // `.` does not match a line terminator: the tail only goes to the first one.
    match rest.find('\\') {
        Some(at) if !rest[at..].contains(['\n', '\r', '\u{2028}', '\u{2029}']) => rest[..at].to_string(),
        Some(at) => {
            // `\\.*$` with a line terminator behind the backslash cannot match from the first backslash; later ones may.
            let mut start = at;
            loop {
                if !rest[start..].contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
                    return rest[..start].to_string();
                }
                match rest[start + 1..].find('\\') {
                    Some(next) => start += 1 + next,
                    None => return rest.to_string(),
                }
            }
        }
        None => rest.to_string(),
    }
}

/// `executeRemoveTablesNode`.
pub fn remove_tables(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(FlowData::Tables(data)) = call.input.one().cloned().filter(|data| data.type_tag() == Some("TableSelection")) else {
        return NodeResult::failure("Invalid input: Expected TableSelection data");
    };
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid node configuration");
    }
    let names: Vec<String> = match config_field(&parsed, "tablesToRemove") {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|item| lower(&bare_table_name(&item.to_js_string())))
            .filter(|name| !name.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let removal: std::collections::HashSet<&str> = names.iter().map(String::as_str).collect();
    let input_taint = call.scope.current_single_input().cloned();
    if removal.is_empty() {
        call.scope.set_narrowed_output(ResultTaint::data(input_taint.unwrap_or_else(DataTaint::clean)), false);
        return NodeResult::ok(Some(FlowData::Tables(data)));
    }
    let mut kept = Vec::new();
    let mut kept_sources: Vec<Vec<usize>> = Vec::new();
    for (index, entry) in data.tables.iter().enumerate() {
        let bare = lower(&bare_table_name(&entry.name));
        let keep = !removal.contains(bare.as_str()) && !removal.contains(lower(&entry.name).as_str());
        if keep {
            kept_sources.push(vec![index]);
            kept.push(Arc::clone(entry));
        }
    }
    // The union is recomputed from what remains: removing a table by name removes its dependence on its partial file.
    call.scope.set_narrowed_output(
        ResultTaint::data(select_entries(input_taint.as_ref(), data.tables.len(), &kept_sources, false)),
        false,
    );
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: kept, source_files: data.source_files.clone() }))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::taint::{InputTaint, TaintScope};

    fn call_with<R>(input: InputData<FlowData>, config: Option<&str>, text: &str, run: impl FnOnce(&mut NodeCall<'_, FlowData>) -> R) -> R {
        let mut scope = TaintScope::new(InputTaint::default());
        let config = config.map(|text| Json::parse(text).unwrap());
        let mut call = NodeCall { node_id: "n", node_type: "x", text_value: text, input: &input, config: config.as_ref(), scope: &mut scope };
        run(&mut call)
    }

    fn json(text: &str) -> InputData<FlowData> {
        InputData::One(FlowData::Json(Json::parse(text).unwrap()))
    }

    fn out(result: &NodeResult<FlowData>) -> String {
        result.data.as_ref().unwrap().to_node_data_json().to_json_string()
    }

    const GROUPED: &str = r#"{"type":"GroupedText","text":["a","b"],"textLines":[["x"],["y","z"]],"groupCount":2}"#;

    #[test]
    fn surround_wraps_the_selected_half_of_grouped_text_and_keeps_the_other() {
        let keys = call_with(json(GROUPED), Some(r#"{"surroundText":"[|]"}"#), "", |c| text_surround(c));
        assert_eq!(out(&keys), r#"{"type":"GroupedText","text":["[a]","[b]"],"textLines":[["x"],["y","z"]],"groupCount":2}"#);
        let lines = call_with(json(GROUPED), Some(r#"{"surroundText":"<","groupedTextSelection":"Text Lines"}"#), "", |c| text_surround(c));
        assert_eq!(out(&lines), r#"{"type":"GroupedText","text":["a","b"],"textLines":[["<x<"],["<y<","<z<"]],"groupCount":2}"#);
    }

    #[test]
    fn surround_handles_plain_strings_arrays_escapes_and_the_empty_text_quirk() {
        let text = call_with(json(r#""v""#), Some(r#"{"surroundText":"\\n|\\t"}"#), "", |c| text_surround(c));
        assert_eq!(out(&text), "{\"type\":\"Text\",\"text\":\"\\nv\\t\"}");
        let list = call_with(json(r#"["a","b"]"#), None, "{|}", |c| text_surround(c));
        assert_eq!(out(&list), r#"{"type":"Text","textLines":["{a}","{b}"]}"#);
        // A structured Text payload gets neither text nor lines: the node's own bug, kept.
        let structured = call_with(json(r#"{"type":"Text","text":"t"}"#), Some(r#"{"surroundText":"-"}"#), "", |c| text_surround(c));
        assert_eq!(out(&structured), r#"{"type":"Text"}"#);
        assert_eq!(call_with(InputData::Null, None, "x", |c| text_surround(c)).error.as_deref(), Some("Invalid input: No input data provided"));
        assert_eq!(call_with(json(r#""""#), None, "x", |c| text_surround(c)).error.as_deref(), Some("Invalid input: No input data provided"));
    }

    #[test]
    fn append_text_branches_by_input_type() {
        let config = Some(r#"{"beforeText":"<","afterText":">"}"#);
        assert_eq!(out(&call_with(json(r#"{"type":"Text","text":"t"}"#), config, "", |c| append_text(c))), r#"{"type":"Text","text":"<t>"}"#);
        assert_eq!(out(&call_with(json(r#"{"type":"Text"}"#), config, "", |c| append_text(c))), r#"{"type":"Text","text":"<undefined>"}"#);
        assert_eq!(out(&call_with(json(r#"["a"]"#), config, "", |c| append_text(c))), r#"{"type":"Text Lines","textLines":["<a>"]}"#);
        assert_eq!(
            out(&call_with(json(r#"{"type":"Text Lines","textLines":["a","b"]}"#), config, "", |c| append_text(c))),
            r#"{"type":"Text Lines","textLines":["<a>","<b>"]}"#
        );
        assert_eq!(
            out(&call_with(json(GROUPED), Some(r#"{"beforeText":"-","groupedTextSelection":"Text"}"#), "", |c| append_text(c))),
            r#"{"type":"GroupedText","text":["-a","-b"],"textLines":[["x"],["y","z"]]}"#
        );
        assert_eq!(call_with(json(r#"{"type":"Other"}"#), config, "", |c| append_text(c)).error.as_deref(), Some("Unsupported input type: Other"));
        assert_eq!(call_with(json("5"), config, "", |c| append_text(c)).error.as_deref(), Some("Unsupported input type: number"));
    }

    #[test]
    fn text_join_uses_keys_then_flattened_lines_and_array_join_semantics() {
        assert_eq!(out(&call_with(json(GROUPED), None, "\\n", |c| text_join(c))), "{\"type\":\"Text\",\"text\":\"a\\nb\"}");
        let only_lines = r#"{"type":"GroupedText","textLines":[["x"],["y","z"]]}"#;
        assert_eq!(out(&call_with(json(only_lines), None, ", ", |c| text_join(c))), r#"{"type":"Text","text":"x, y, z"}"#);
        assert_eq!(out(&call_with(json(r#"["a",null,1]"#), None, "", |c| text_join(c))), "{\"type\":\"Text\",\"text\":\"a\\n\\n1\"}");
        assert_eq!(call_with(json(r#"{"type":"GroupedText"}"#), None, "", |c| text_join(c)).error.as_deref(), Some("GroupedText input does not contain text or textLines"));
        assert_eq!(call_with(json(r#"{"type":"Text"}"#), None, "", |c| text_join(c)).error.as_deref(), Some("Invalid input: Expected Text Lines or GroupedText"));
    }

    #[test]
    fn grouped_columns_to_text_expands_dollar_patterns_in_keys_and_checks_lengths() {
        let config = Some(r#"{"pattern":"{0}={1}","joinSeparator":"\\n"}"#);
        assert_eq!(out(&call_with(json(GROUPED), config, "", |c| grouped_columns_to_text(c))), "{\"type\":\"Text\",\"text\":\"a=x\\nb=y, z\"}");
        // Audit B1: `$&` in a key is the matched `{0}`, `$$` is a dollar, `$1` stays.
        let dollars = r#"{"type":"GroupedText","text":["k$&","$$","$1"],"textLines":[["1"],["2"],["3"]]}"#;
        assert_eq!(
            out(&call_with(json(dollars), Some(r#"{"pattern":"{0}|{1}","joinSeparator":";"}"#), "", |c| grouped_columns_to_text(c))),
            r#"{"type":"Text","text":"k{0}|1;$|2;$1|3"}"#
        );
        let uneven = r#"{"type":"GroupedText","text":["a"],"textLines":[]}"#;
        assert_eq!(call_with(json(uneven), None, "", |c| grouped_columns_to_text(c)).error.as_deref(), Some("Mismatched keys and values arrays: 1 keys, 0 value arrays"));
        assert_eq!(call_with(json(r#"{"type":"Text"}"#), None, "", |c| grouped_columns_to_text(c)).error.as_deref(), Some("Invalid input: Expected GroupedText"));
        // Without a config the text value is the pattern.
        assert_eq!(out(&call_with(json(GROUPED), None, "{0}", |c| grouped_columns_to_text(c))), "{\"type\":\"Text\",\"text\":\"a\\nb\"}");
    }

    #[test]
    fn bare_table_names_drop_the_db_prefix_and_everything_after_the_folder() {
        assert_eq!(bare_table_name("db\\land_units_tables\\data__"), "land_units_tables");
        assert_eq!(bare_table_name("land_units_tables"), "land_units_tables");
        assert_eq!(bare_table_name("db\\x\\y\\z"), "x");
    }

    #[test]
    fn remove_tables_checks_input_and_config() {
        let tables = InputData::One(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![], source_files: vec![] })));
        assert_eq!(call_with(InputData::Null, None, "", remove_tables).error.as_deref(), Some("Invalid input: Expected TableSelection data"));
        let none = call_with(tables, Some("null"), "", remove_tables);
        assert_eq!(none.error.as_deref(), Some("Invalid node configuration"));
        let empty = InputData::One(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![], source_files: vec![] })));
        let passthrough = call_with(empty, Some(r#"{"tablesToRemove":[" ","db\\"]}"#), "", remove_tables);
        assert!(passthrough.success);
    }
}
