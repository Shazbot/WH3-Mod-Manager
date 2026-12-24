//! `edittextfile`: literal, insert, delete, replace and regexReplace edits on text files in packs, a Lua function
//! selector, and the guards (`skipIfContains` / `skipConditions`). Port of `executeEditTextFileNode`
//! (`nodeExecutor.ts`) and `textFileEdits.ts`.
//!
//! Text is kept as UTF-16 all the way (offsets, `slice`, `indexOf` and lone surrogates behave as in JS).
//!
//! * Accepted differences: D-B21 (a file that is not valid UTF-8 is skipped with a warning (left untouched) instead of
//!   being rewritten lossily; overlapping XML matches are an error, which belongs to the XML mode) and D-B2 (manual runs
//!   show the non-required "matched nothing" warnings, as in Pack File Operations). Regex and Lua parse errors keep the
//!   TypeScript wording around the engine's own text (D-ENGINE-TEXT).
//! * The XML selector mode runs on `xmldom` (htmlparser2 and dom-serializer in XML mode) and `cssselect` (css-what and
//!   css-select); the formatters on `xmlformat` (fast-xml-parser). D-B21 also covers overlapping XML matches: an error.
//! * `:first`, `:last`, `:eq`, `:nth`, `:gt`, `:lt`, `:even` and `:odd` follow cheerio-select (`cssselect::select`).
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::{is_trim_char, js_trim};
use crate::json::Json;
use crate::model::NodeResult;
use crate::nodes::cssselect::select;
use crate::nodes::generate::regex_replace_ranges;
use crate::nodes::get_node_config;
use crate::nodes::luafn::function_declarations;
use crate::nodes::packops::{pack_priority, raw_entry};
use crate::nodes::sources::is_pack_source;
use crate::nodes::xmldom::{parse_document, render};
use crate::nodes::xmlformat::{auto_indent_fragment, format_xml_document};
use crate::tables::{has_vanilla_pack_index, pack_index, vanilla_files_matching, vanilla_pack_containing, EntryOutput, TableEntry};

type Res<T> = Result<T, String>;

const BOM: u16 = 0xFEFF;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text_of(slice: &[u16]) -> String {
    String::from_utf16_lossy(slice)
}

/// `indexOf` on UTF-16 text (`from` past the end finds nothing; a needle is never empty here).
fn index_of(haystack: &[u16], needle: &[u16], from: usize) -> Option<usize> {
    if needle.is_empty() || from > haystack.len() || needle.len() > haystack.len() - from {
        return None;
    }
    haystack[from..].windows(needle.len()).position(|window| window == needle).map(|at| at + from)
}

fn includes(haystack: &[u16], needle: &[u16]) -> bool {
    needle.is_empty() || index_of(haystack, needle, 0).is_some()
}

// ---------------------------------------------------------------------------------------------------------------
// Rules

struct Condition {
    value: Vec<u16>,
    or: bool,
}

struct Rule {
    id: String,
    target_match: Option<String>,
    target: String,
    mode: Option<String>,
    selector: Vec<u16>,
    selector_text: String,
    selector_end: Vec<u16>,
    attribute_name: String,
    operation: Option<String>,
    value: Vec<u16>,
    skip_if_contains: Vec<u16>,
    conditions: Vec<Condition>,
    required: bool,
    target_regex: Option<regress::Regex>,
}

fn string_of(rule: &Json, key: &str) -> Option<String> {
    match rule.get(key) {
        None | Some(Json::Null) => None,
        Some(value) => Some(value.to_js_string()),
    }
}

impl Rule {
    /// The rules `executeEditTextFileNode` keeps: `rule && (targetMatch === "input" || rule.target) && rule.selector`.
    fn parse(rule: &Json) -> Option<Rule> {
        if !rule.is_truthy() {
            return None;
        }
        let target_match = rule.get("targetMatch").and_then(Json::as_str).map(str::to_string);
        let truthy = |key: &str| rule.get(key).is_some_and(Json::is_truthy);
        if !(target_match.as_deref() == Some("input") || truthy("target")) || !truthy("selector") {
            return None;
        }
        let target = string_of(rule, "target").unwrap_or_default();
        let selector_text = string_of(rule, "selector").unwrap_or_default();
        let mut conditions = Vec::new();
        if let Some(Json::Arr(items)) = rule.get("skipConditions") {
            for item in items {
                conditions.push(Condition {
                    value: string_of(item, "value").filter(|_| item.get("value").is_some_and(Json::is_truthy)).map(|text| units(&text)).unwrap_or_default(),
                    or: item.get("operator").and_then(Json::as_str) == Some("or"),
                });
            }
        }
        let target_regex = (target_match.as_deref() == Some("regex"))
            .then(|| regress::Regex::from_unicode(target.encode_utf16().map(u32::from), regress::Flags::from("i")).ok())
            .flatten();
        Some(Rule {
            id: string_of(rule, "id").unwrap_or_else(|| "undefined".to_string()),
            target_match,
            target,
            mode: rule.get("mode").and_then(Json::as_str).map(str::to_string),
            selector: units(&selector_text),
            selector_text,
            selector_end: units(&string_of(rule, "selectorEnd").unwrap_or_default()),
            attribute_name: if truthy("attributeName") { string_of(rule, "attributeName").unwrap_or_default() } else { String::new() },
            operation: rule.get("operation").and_then(Json::as_str).map(str::to_string),
            value: units(&string_of(rule, "value").unwrap_or_default()),
            skip_if_contains: if truthy("skipIfContains") { units(&string_of(rule, "skipIfContains").unwrap_or_default()) } else { Vec::new() },
            conditions,
            required: truthy("required"),
            target_regex,
        })
    }

    fn operation(&self) -> &str {
        self.operation.as_deref().unwrap_or("")
    }
}

fn normalize_pack_path(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

/// `matchesTextFileTarget`.
fn matches_target(file_path: &str, rule: &Rule) -> bool {
    if rule.target_match.as_deref() == Some("input") {
        return true;
    }
    let target = js_trim(&rule.target);
    if target.is_empty() {
        return false;
    }
    let normalized = normalize_pack_path(file_path);
    match rule.target_match.as_deref() {
        Some("regex") => rule.target_regex.as_ref().is_some_and(|regex| regex.find_from_ucs2(&units(file_path), 0).next().is_some()),
        Some("name") => normalized.rsplit('\\').next().unwrap_or("") == normalize_pack_path(target),
        _ => normalized == normalize_pack_path(target),
    }
}

/// `matchesTextFileSkipConditions`.
fn matches_skip_conditions(text: &[u16], rule: &Rule) -> bool {
    let mut conditions: Vec<(&[u16], bool)> = Vec::new();
    let mut pending_or = false;
    for condition in &rule.conditions {
        if condition.value.is_empty() {
            if condition.or {
                pending_or = true;
            }
            continue;
        }
        conditions.push((&condition.value, !conditions.is_empty() && (pending_or || condition.or)));
        pending_or = false;
    }
    if conditions.is_empty() {
        return !rule.skip_if_contains.is_empty() && includes(text, &rule.skip_if_contains);
    }
    let mut any_group = false;
    let mut current = true;
    for (index, (value, or)) in conditions.iter().enumerate() {
        let contains = includes(text, value);
        if index > 0 && *or {
            any_group = any_group || current;
            current = contains;
        } else {
            current = current && contains;
        }
    }
    any_group || current
}

// ---------------------------------------------------------------------------------------------------------------
// Edits

struct Range {
    start: usize,
    end: usize,
    replacement: Vec<u16>,
}

/// `applyRanges`: stable descending sort on `start`, then `slice(0, start) + replacement + slice(end)` back to front.
fn apply_ranges(text: &[u16], mut ranges: Vec<Range>) -> Vec<u16> {
    ranges.sort_by_key(|range| std::cmp::Reverse(range.start));
    let mut edited = text.to_vec();
    for range in ranges {
        let length = edited.len();
        let mut next = edited[..range.start.min(length)].to_vec();
        next.extend_from_slice(&range.replacement);
        next.extend_from_slice(&edited[range.end.min(length)..]);
        edited = next;
    }
    edited
}

/// `rangeForOperation`.
fn range_for_operation(rule: &Rule, start: usize, end: usize, matched: &[u16]) -> Range {
    match rule.operation() {
        "delete" => Range { start, end, replacement: Vec::new() },
        "insertBetween" | "insertBefore" => Range { start, end: start, replacement: rule.value.clone() },
        "insertAfter" => Range { start: end, end, replacement: rule.value.clone() },
        _ => Range { start, end, replacement: if rule.value.is_empty() { matched.to_vec() } else { rule.value.clone() } },
    }
}

/// `applyLiteralRule`.
fn literal_ranges(text: &[u16], rule: &Rule) -> Vec<Range> {
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(index) = index_of(text, &rule.selector, from) {
        let end = index + rule.selector.len();
        ranges.push(range_for_operation(rule, index, end, &rule.selector));
        from = end;
    }
    ranges
}

/// `applyBetweenRule`.
fn between_ranges(text: &[u16], rule: &Rule) -> Result<Vec<Range>, String> {
    if rule.selector.is_empty() || rule.selector_end.is_empty() {
        return Err("needs both an opening and a closing snippet to insert between".to_string());
    }
    let mut ranges = Vec::new();
    let mut from = 0;
    while let Some(opening) = index_of(text, &rule.selector, from) {
        let gap = opening + rule.selector.len();
        let Some(closing) = index_of(text, &rule.selector_end, gap) else { break };
        ranges.push(Range { start: gap, end: gap, replacement: rule.value.clone() });
        from = closing + rule.selector_end.len();
    }
    Ok(ranges)
}

/// The name of `^function\s+([\w.:]+)$`, when the selector is that.
fn lua_function_name(selector: &[u16]) -> Option<String> {
    let text = String::from_utf16(selector).ok()?;
    let rest = text.strip_prefix("function")?;
    let name = rest.trim_start_matches(is_trim_char);
    if name.len() == rest.len() || name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':')) {
        return None;
    }
    Some(name.to_string())
}

/// `applyLuaRule`.
fn lua_ranges(text: &[u16], rule: &Rule) -> Result<Vec<Range>, String> {
    let Some(wanted) = lua_function_name(&rule.selector) else { return Ok(literal_ranges(text, rule)) };
    let functions = function_declarations(&text_of(text)).map_err(|message| format!("could not be parsed as Lua: {message}"))?;
    Ok(functions
        .iter()
        .filter(|function| function.name == wanted || function.name.replace('.', ":") == wanted)
        .map(|function| range_for_operation(rule, function.start, function.end, &text[function.start..function.end]))
        .collect())
}

/// cheerio's `isHtml(selector)`: a selector that looks like markup is parsed as markup.
fn looks_like_markup(selector: &[u16]) -> bool {
    let Some(start) = selector.iter().position(|unit| *unit == 60) else { return false };
    if start + 3 > selector.len() {
        return false;
    }
    let tag_char = selector[start + 1];
    (matches!(tag_char, 0x61..=0x7a | 0x41..=0x5a) || tag_char == 33) && selector[start + 2..].contains(&62)
}

/// `applyXmlRule`: the elements the selector picks, as ranges of the source.
fn xml_ranges(text: &[u16], rule: &Rule) -> Result<Vec<Range>, String> {
    let selector = &rule.selector_text;
    let (mut dom, nodes) = if looks_like_markup(&rule.selector) {
        let dom = parse_document(&rule.selector);
        let nodes = dom.nodes[dom.document()].children.clone();
        (dom, nodes)
    } else {
        let dom = parse_document(text);
        let found = select(&dom, selector).map_err(|message| format!("invalid selector '{selector}': {message}"))?;
        (dom, found)
    };
    let mut ranges = Vec::new();
    for id in nodes {
        let (Some(start), Some(end_index)) = (dom.nodes[id].start_index, dom.nodes[id].end_index) else { continue };
        let end = (end_index + 1).max(0) as usize;
        if rule.operation() == "setAttribute" {
            if rule.attribute_name.is_empty() {
                continue;
            }
            dom.set_attrib(id, &rule.attribute_name, &text_of(&rule.value));
            ranges.push(Range { start, end, replacement: units(&render(&dom, id)) });
            continue;
        }
        let matched: &[u16] = if start < end { &text[start.min(text.len())..end.min(text.len())] } else { &[] };
        ranges.push(range_for_operation(rule, start, end, matched));
    }
    Ok(ranges)
}

/// D-B21: TypeScript splices nested matches into a corrupt file; two XML matches that overlap are an error.
fn ensure_disjoint(file_path: &str, rule: &Rule, ranges: &[Range]) -> Result<(), String> {
    let mut spans: Vec<(usize, usize)> = ranges.iter().filter(|range| range.end > range.start).map(|range| (range.start, range.end)).collect();
    spans.sort();
    if spans.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return Err(format!("{file_path} has overlapping XML matches for selector '{}'", rule.selector_text));
    }
    Ok(())
}

struct EditResult {
    text: Vec<u16>,
    counts: HashMap<String, usize>,
    skipped: Vec<String>,
    errors: Vec<String>,
}

/// `applyTextFileEdits`; `Err` is the overlapping XML matches of D-B21.
fn apply_edits(file_path: &str, text: &[u16], rules: &[&Rule], formatter: &str) -> Result<EditResult, String> {
    let mut result = EditResult { text: text.to_vec(), counts: HashMap::new(), skipped: Vec::new(), errors: Vec::new() };
    for rule in rules {
        if !matches_target(file_path, rule) {
            continue;
        }
        if matches_skip_conditions(&result.text, rule) {
            if !result.skipped.contains(&rule.id) {
                result.skipped.push(rule.id.clone());
            }
            result.counts.entry(rule.id.clone()).or_insert(0);
            continue;
        }
        let is_xml = rule.mode.as_deref() == Some("xml");
        let outcome: Result<Vec<Range>, String> = if rule.operation() == "insertBetween" {
            between_ranges(&result.text, rule)
        } else if rule.operation() == "regexReplace" {
            regex_replace_ranges(&rule.selector_text, &result.text, &rule.value)
                .map(|matches| matches.into_iter().map(|(start, end, replacement)| Range { start, end, replacement }).collect())
                .map_err(|reason| format!("invalid regular expression '{}': Invalid regular expression: /{}/g: {reason}", rule.selector_text, rule.selector_text))
        } else if is_xml {
            let ranges = xml_ranges(&result.text, rule);
            if let Ok(found) = &ranges {
                ensure_disjoint(file_path, rule, found)?;
            }
            ranges
        } else if rule.mode.as_deref() == Some("lua") {
            lua_ranges(&result.text, rule)
        } else {
            Ok(literal_ranges(&result.text, rule))
        };
        match outcome {
            Err(error) => {
                result.errors.push(format!("{file_path} {error}"));
                result.counts.entry(rule.id.clone()).or_insert(0);
            }
            Ok(mut ranges) => {
                *result.counts.entry(rule.id.clone()).or_insert(0) += ranges.len();
                if formatter == "autoIndent" && is_xml && rule.operation() != "delete" && rule.operation() != "setAttribute" {
                    let source = text_of(&result.text);
                    for range in ranges.iter_mut() {
                        let formatted = auto_indent_fragment(&source, &text_of(&range.replacement), range.start, rule.operation());
                        if let Some(error) = formatted.error {
                            result.errors.push(format!("{file_path} {error}"));
                        }
                        range.replacement = units(&formatted.text);
                    }
                }
                result.text = apply_ranges(&result.text, ranges);
            }
        }
    }
    if (formatter == "prettyXml" || formatter == "compactXml") && rules.iter().any(|rule| rule.mode.as_deref() == Some("xml") && matches_target(file_path, rule)) {
        let formatted = format_xml_document(&text_of(&result.text), formatter == "prettyXml");
        result.text = units(&formatted.text);
        if let Some(error) = formatted.error {
            result.errors.push(format!("{file_path} {error}"));
        }
    }
    Ok(result)
}

// ---------------------------------------------------------------------------------------------------------------
// The node

fn failure(message: impl Into<String>) -> Res<NodeResult<FlowData>> {
    Ok(NodeResult::failure(message))
}

fn selection(tables: Vec<Arc<TableEntry>>, source_files: Vec<Json>) -> FlowData {
    FlowData::Tables(Arc::new(TableSelectionData { tables, source_files }))
}

/// What one node run has seen of its rules.
struct Report {
    counts: HashMap<String, usize>,
    guard_skipped: HashSet<String>,
    warnings: Vec<String>,
}

impl Report {
    fn record(&mut self, result: &EditResult) {
        for (id, count) in &result.counts {
            *self.counts.entry(id.clone()).or_insert(0) += count;
        }
        self.guard_skipped.extend(result.skipped.iter().cloned());
        self.warnings.extend(result.errors.iter().cloned());
    }

    /// D-B21: the file is left untouched and the rules aimed at it are accounted for by the warning.
    fn skip_invalid_utf8(&mut self, name: &str, rules: &[&Rule]) {
        self.warnings.push(format!("{name} is not valid UTF-8 and was skipped"));
        for rule in rules {
            if matches_target(name, rule) {
                self.guard_skipped.insert(rule.id.clone());
            }
        }
    }
}

/// The text of a file with its BOM taken off (`None`: not UTF-8) and whether it had one.
fn decode(bytes: &[u8]) -> Option<(Vec<u16>, bool)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut all = units(text);
    let bom = all.first() == Some(&BOM);
    if bom {
        all.remove(0);
    }
    Some((all, bom))
}

fn encode(text: &[u16], bom: bool) -> Vec<u8> {
    let mut out = String::new();
    if bom {
        out.push('\u{feff}');
    }
    out.push_str(&text_of(text));
    out.into_bytes()
}

/// `executeEditTextFileNode`.
pub fn edit_text_file(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Res<NodeResult<FlowData>> {
    let input = call.input.one().cloned();
    let (tables_input, pack_files): (Option<Arc<TableSelectionData>>, Vec<Json>) = match &input {
        Some(FlowData::Tables(selection)) => (Some(Arc::clone(selection)), Vec::new()),
        Some(FlowData::Json(json)) if json.get("type").and_then(Json::as_str) == Some("PackFiles") => (None, json.get("files").and_then(Json::as_arr).cloned().unwrap_or_default()),
        _ => return failure("Invalid input: Expected PackFiles or TableSelection data"),
    };
    let Some(parsed) = get_node_config(call.config, call.text_value).filter(Json::is_truthy) else { return failure("Invalid node configuration") };
    let rule_values: Vec<&Json> = match parsed.get("textFileRules") {
        None => Vec::new(),
        Some(value) if !value.is_truthy() => Vec::new(),
        Some(Json::Arr(items)) => items.iter().collect(),
        Some(_) => return Err("(parsed.textFileRules || []).filter is not a function".to_string()),
    };
    let rules: Vec<Rule> = rule_values.into_iter().filter_map(Rule::parse).collect();
    if rules.is_empty() {
        return Ok(NodeResult::ok(Some(match tables_input {
            Some(selection_in) => selection(selection_in.tables.clone(), selection_in.source_files.clone()),
            None => selection(Vec::new(), pack_files),
        })));
    }
    let formatter = match parsed.get("textFileFormatter") {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => "none".to_string(),
    };
    let rule_refs: Vec<&Rule> = rules.iter().collect();
    let unattended = !ctx.is_manual_run;
    let mut report = Report { counts: HashMap::new(), guard_skipped: HashSet::new(), warnings: Vec::new() };
    let mut out: Vec<Arc<TableEntry>> = Vec::new();

    let source_files_of_result;
    if let Some(selection_in) = &tables_input {
        source_files_of_result = selection_in.source_files.clone();
        for entry in &selection_in.tables {
            let name = entry.output.as_ref().and_then(|output| output.file_name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| entry.name.clone());
            let Some(raw) = entry.table.raw.as_ref() else {
                out.push(Arc::clone(entry));
                continue;
            };
            let Some((text, bom)) = decode(raw) else {
                report.skip_invalid_utf8(&name, &rule_refs);
                out.push(Arc::clone(entry));
                continue;
            };
            let result = match apply_edits(&name, &text, &rule_refs, &formatter) {
                Ok(result) => result,
                Err(message) => return failure(message),
            };
            report.record(&result);
            if result.text == text {
                out.push(Arc::clone(entry));
                continue;
            }
            let bytes = encode(&result.text, bom);
            let mut table = entry.table.with_rows(None);
            table.name = name.clone();
            table.file_size = bytes.len() as u32;
            table.raw = Some(Arc::new(bytes));
            let previous = entry.output.as_ref();
            out.push(Arc::new(TableEntry {
                name: name.clone(),
                file_name: name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::new(table),
                adjusted: entry.adjusted.clone(),
                output: Some(EntryOutput {
                    file_name: Some(name),
                    replaces_source_pack_path: previous.and_then(|output| output.replaces_source_pack_path.clone()),
                    output_path_prefix: previous.and_then(|output| output.output_path_prefix.clone()),
                    output_path_suffix: previous.and_then(|output| output.output_path_suffix.clone()),
                }),
            }));
        }
    } else {
        source_files_of_result = pack_files.clone();
        if let Err(message) = edit_pack_files(ctx, &parsed, &pack_files, &rule_refs, &formatter, &mut report, &mut out) {
            return failure(message);
        }
    }

    for rule in &rules {
        if report.counts.get(&rule.id).copied().unwrap_or(0) > 0 || report.guard_skipped.contains(&rule.id) || (unattended && !rule.required) {
            continue;
        }
        let target = if rule.target_match.as_deref() == Some("input") { "previous output".to_string() } else { format!("'{}'", rule.target) };
        report.warnings.push(format!("Rule targeting {target} with selector '{}' matched nothing", rule.selector_text));
    }
    let mut result = NodeResult::ok(Some(selection(out, source_files_of_result)));
    if !report.warnings.is_empty() {
        result.warnings = Some(report.warnings);
    }
    Ok(result)
}

/// The PackFiles route: which pack's copy of each targeted file wins, then edit that copy.
fn edit_pack_files(ctx: &mut FlowContext, parsed: &Json, pack_files: &[Json], rules: &[&Rule], formatter: &str, report: &mut Report, out: &mut Vec<Arc<TableEntry>>) -> Res<()> {
    let pack_rules: Vec<&Rule> = rules.iter().copied().filter(|rule| rule.target_match.as_deref() != Some("input")).collect();
    let ranks = pack_priority(ctx);
    let text_of_key = |file: &Json, key: &str| file.get(key).map(Json::to_js_string).unwrap_or_default();
    let flow_source = parsed.get("flowSourcePack").map(Json::to_js_string).unwrap_or_default();
    let ignore_source = parsed.get("ignoreFlowSourcePack").is_some_and(Json::is_truthy);
    let source_files: Vec<&Json> = pack_files.iter().filter(|file| !ignore_source || !is_pack_source(&text_of_key(file, "name"), &text_of_key(file, "path"), &flow_source)).collect();
    let loaded = |file: &&Json| file.get("loaded").is_some_and(Json::is_truthy);
    let vanilla_names: HashSet<String> = ctx.env.app_data.all_vanilla_pack_names.iter().cloned().collect();
    let is_vanilla = |file: &Json| vanilla_names.contains(&text_of_key(file, "name"));
    let vanilla_index = source_files.iter().filter(|file| loaded(file)).any(|file| is_vanilla(file)) && has_vanilla_pack_index(ctx);
    let mut indexed_vanilla: HashMap<String, String> = HashMap::new();
    if vanilla_index {
        for file in source_files.iter().filter(|file| loaded(file)).filter(|file| is_vanilla(file)) {
            indexed_vanilla.insert(lower(&text_of_key(file, "name")), text_of_key(file, "path"));
        }
    }

    // `targetedNamesByPack` and `originalNamesByPack`: lower-cased names decide the winner, the pack's spelling is read.
    let mut targeted: Vec<(String, Vec<String>)> = Vec::new();
    let mut originals: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut record = |pack_path: &str, names: Vec<String>, targeted: &mut Vec<(String, Vec<String>)>| {
        let mut keys: Vec<String> = Vec::new();
        let mut map: HashMap<String, String> = HashMap::new();
        for name in names {
            let key = lower(&name);
            if !map.contains_key(&key) {
                keys.push(key.clone());
            }
            map.insert(key, name);
        }
        originals.insert(pack_path.to_string(), map);
        targeted.push((pack_path.to_string(), keys));
    };

    for file in source_files.iter().filter(|file| loaded(file)) {
        if vanilla_index && indexed_vanilla.contains_key(&lower(&text_of_key(file, "name"))) {
            continue;
        }
        let path = text_of_key(file, "path");
        let Ok(index) = pack_index(ctx, &path) else { continue };
        let names: Vec<String> = index.files.iter().filter(|entry| pack_rules.iter().any(|rule| matches_target(&entry.name, rule))).map(|entry| entry.name.clone()).collect();
        record(&path, names, &mut targeted);
    }

    if vanilla_index && !indexed_vanilla.is_empty() {
        // `resolveVanillaTargets`: exact paths by binary search, everything else in one walk (a Map: a later set keeps the position).
        let mut winners: Vec<(String, String)> = Vec::new();
        let set = |name: String, pack: String, winners: &mut Vec<(String, String)>| match winners.iter_mut().find(|(existing, _)| *existing == name) {
            Some(slot) => slot.1 = pack,
            None => winners.push((name, pack)),
        };
        for rule in pack_rules.iter().filter(|rule| rule.target_match.as_deref() == Some("path")) {
            let name = normalize_pack_path(js_trim(&rule.target));
            if name.is_empty() {
                continue;
            }
            if let Some(pack) = vanilla_pack_containing(ctx, &name) {
                set(name, pack, &mut winners);
            }
        }
        let scan_rules: Vec<&Rule> = pack_rules.iter().copied().filter(|rule| rule.target_match.as_deref() != Some("path")).collect();
        if !scan_rules.is_empty() {
            for (name, pack) in vanilla_files_matching(ctx, &|name| scan_rules.iter().any(|rule| matches_target(name, rule))) {
                set(name, pack, &mut winners);
            }
        }
        let mut by_pack: Vec<(String, Vec<String>)> = Vec::new();
        for (name, pack) in winners {
            let Some(path) = indexed_vanilla.get(&lower(&pack)) else { continue };
            match by_pack.iter_mut().find(|(existing, _)| existing == path) {
                Some(slot) => slot.1.push(name),
                None => by_pack.push((path.clone(), vec![name])),
            }
        }
        for (path, names) in by_pack {
            record(&path, names, &mut targeted);
        }
    }

    // `resolveFileSourcePacks`: the highest rank per file, the first listed pack on a tie; a Map in first-seen order.
    let mut source_pack: Vec<(String, i64, String)> = Vec::new();
    for (pack_path, names) in &targeted {
        let rank = ranks.get(pack_path).map_or(-1, |rank| *rank as i64);
        for name in names {
            match source_pack.iter_mut().find(|(existing, _, _)| existing == name) {
                Some(slot) => {
                    if slot.1 < rank {
                        slot.1 = rank;
                        slot.2 = pack_path.clone();
                    }
                }
                None => source_pack.push((name.clone(), rank, pack_path.clone())),
            }
        }
    }
    let mut by_winner: Vec<(String, Vec<String>)> = Vec::new();
    for (name, _, pack_path) in source_pack {
        match by_winner.iter_mut().find(|(existing, _)| *existing == pack_path) {
            Some(slot) => slot.1.push(name),
            None => by_winner.push((pack_path, vec![name])),
        }
    }

    for (pack_path, names) in by_winner {
        let Ok(index) = pack_index(ctx, &pack_path) else { continue };
        for name in names {
            let name = originals.get(&pack_path).and_then(|map| map.get(&name)).cloned().unwrap_or(name);
            if !index.files.iter().any(|file| file.name == name) {
                continue;
            }
            let Ok(bytes) = index.payload_of(&name) else { continue };
            let Some((text, bom)) = decode(&bytes) else {
                report.skip_invalid_utf8(&name, rules);
                continue;
            };
            let result = apply_edits(&name, &text, rules, formatter)?;
            report.record(&result);
            if result.text == text {
                continue;
            }
            out.push(raw_entry(&name, &index.name, &index.path, Arc::new(encode(&result.text, bom)), None));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(json: &str) -> Rule {
        Rule::parse(&Json::parse(json).unwrap()).unwrap()
    }

    fn run(text: &str, rules: &[Rule]) -> EditResult {
        let refs: Vec<&Rule> = rules.iter().collect();
        apply_edits("a.txt", &units(text), &refs, "none").unwrap()
    }

    #[test]
    fn literal_insert_delete_replace_and_between() {
        let rules = [
            rule(r#"{"id":"a","targetMatch":"name","target":"a.txt","mode":"text","selector":"foo","operation":"insertAfter","value":"!"}"#),
            rule(r#"{"id":"b","targetMatch":"name","target":"a.txt","mode":"text","selector":"[","selectorEnd":"]","operation":"insertBetween","value":"-"}"#),
        ];
        let result = run("foo [x] foo [y", &rules);
        assert_eq!(text_of(&result.text), "foo! [-x] foo! [y");
        assert_eq!(result.counts["a"], 2);
        assert_eq!(result.counts["b"], 1);
    }

    #[test]
    fn regex_replace_expands_dollar_patterns_and_reports_a_bad_pattern() {
        let rules = [rule(r#"{"id":"r","targetMatch":"name","target":"a.txt","mode":"text","selector":"(a)(b)?","operation":"regexReplace","value":"[$2$1$&$$]"}"#)];
        let result = run("a ab", &rules);
        assert_eq!(text_of(&result.text), "[aa$] [baab$]");
        let bad = [rule(r#"{"id":"r","targetMatch":"name","target":"a.txt","mode":"text","selector":"[","operation":"regexReplace","value":"x"}"#)];
        assert!(run("a", &bad).errors[0].starts_with("a.txt invalid regular expression '[': "));
    }

    #[test]
    fn guards_and_overlapping_lua_deletes_follow_javascript() {
        let guarded = [rule(r#"{"id":"g","targetMatch":"name","target":"a.txt","mode":"text","selector":"x","operation":"replace","value":"y","skipConditions":[{"value":"nope"},{"value":"x","operator":"and"},{"value":"zz","operator":"or"}]}"#)];
        assert_eq!(text_of(&run("x zz", &guarded).text), "x zz");
        assert_eq!(text_of(&run("x", &guarded).text), "y");
        assert_eq!(run("x zz", &guarded).skipped, vec!["g".to_string()]);
        let nested = [rule(r#"{"id":"d","targetMatch":"name","target":"a.txt","mode":"lua","selector":"function outer","operation":"delete"}"#)];
        assert_eq!(text_of(&run("function outer() function inner() end end", &nested).text), "");
        assert_eq!(lua_function_name(&units("function  a.b:c")).as_deref(), Some("a.b:c"));
        assert_eq!(lua_function_name(&units("function a b")), None);
    }

    // The cases of `test/nodeGraph/textFileEdits.node.test.ts` and `editTextFileVanillaTarget.node.test.ts`.

    /// The test rule of the TypeScript suite (`id` r1, a name target `x.xml`, XML replace) with `fields` over it.
    fn case_rule(fields: serde_json::Value) -> Rule {
        let mut value = serde_json::json!({ "id": "r1", "targetMatch": "name", "target": "x.xml", "mode": "xml", "selector": "-", "operation": "replace" });
        value.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        rule(&value.to_string())
    }

    struct Applied {
        text: String,
        counts: HashMap<String, usize>,
        skipped: Vec<String>,
        errors: Vec<String>,
    }

    fn apply(path: &str, text: &str, rules: &[Rule], formatter: &str) -> Applied {
        let refs: Vec<&Rule> = rules.iter().collect();
        let result = apply_edits(path, &units(text), &refs, formatter).unwrap();
        Applied { text: text_of(&result.text), counts: result.counts, skipped: result.skipped, errors: result.errors }
    }

    const MESH: &str = "<VARIANT_MESH>\n  <SLOT name=\"body\"   attach_point=\"root\">\n    <MESH model='emp_body.rigid_model_v2' />\n  </SLOT>\n  <SLOT name=\"head\">\n    <MESH model=\"emp_head.rigid_model_v2\"/>\n  </SLOT>\n</VARIANT_MESH>";

    fn edit_mesh(fields: serde_json::Value) -> Applied {
        apply("x.xml", MESH, &[case_rule(fields)], "none")
    }

    #[test]
    fn targets_match_by_path_name_regex_and_input() {
        const PATH: &str = "variantmeshes\\variantmeshdefinitions\\emp_spearmen.variantmeshdefinition";
        let matches = |path: &str, kind: &str, target: &str| {
            matches_target(path, &case_rule(serde_json::json!({ "targetMatch": kind, "target": target })))
        };
        assert!(matches(PATH, "path", PATH));
        assert!(!matches(PATH, "path", "emp_spearmen.variantmeshdefinition"));
        assert!(matches(PATH, "path", "variantmeshes/variantmeshdefinitions/emp_spearmen.variantmeshdefinition"));
        assert!(matches(PATH, "name", "emp_spearmen.variantmeshdefinition"));
        assert!(matches("somewhere\\else\\emp_spearmen.variantmeshdefinition", "name", "emp_spearmen.variantmeshdefinition"));
        assert!(!matches("a\\emp_spearmen_other.variantmeshdefinition", "name", "emp_spearmen.variantmeshdefinition"));
        assert!(matches(PATH, "regex", "emp_.*\\.variantmeshdefinition$"));
        assert!(!matches(PATH, "regex", "^script\\\\"));
        assert!(matches(PATH, "name", "EMP_SPEARMEN.VARIANTMESHDEFINITION"));
        assert!(!matches(PATH, "name", "  "));
        assert!(!matches(PATH, "regex", "[unclosed"));
        // An input target needs no `target` at all (an empty string fails the rule filter only for other kinds).
        assert!(matches(PATH, "input", ""));
        // Name matching compares the last segment only, so a path typed there never matches.
        const UI: &str = "ui\\campaign ui\\objectives.twui.xml";
        assert!(!matches(UI, "name", UI));
        assert!(matches(UI, "name", "objectives.twui.xml"));
    }

    #[test]
    fn xml_rules_edit_elements_and_keep_the_rest_of_the_file() {
        use serde_json::json;
        let result = edit_mesh(json!({ "selector": "SLOT[name=\"head\"] MESH", "operation": "setAttribute", "attributeName": "model", "value": "new.rigid_model_v2" }));
        assert!(result.text.contains("<MESH model=\"new.rigid_model_v2\"/>"), "{}", result.text);
        assert!(result.text.contains("<SLOT name=\"body\"   attach_point=\"root\">"));
        assert!(result.text.contains("<MESH model='emp_body.rigid_model_v2' />"));
        assert_eq!(result.counts["r1"], 1);

        let result = edit_mesh(json!({ "selector": "SLOT[name=\"head\"]", "value": "<SLOT name=\"head\"/>" }));
        assert!(result.text.contains("<SLOT name=\"head\"/>"));
        assert!(!result.text.contains("emp_head.rigid_model_v2"));

        let result = edit_mesh(json!({ "selector": "SLOT[name=\"head\"]", "operation": "delete" }));
        assert!(!result.text.contains("name=\"head\""));
        assert!(result.text.contains("name=\"body\""));

        let before = edit_mesh(json!({ "selector": "SLOT[name=\"body\"]", "operation": "insertBefore", "value": "<!--first-->" }));
        assert!(before.text.find("<!--first-->").unwrap() < before.text.find("name=\"body\"").unwrap());
        let after = edit_mesh(json!({ "selector": "SLOT[name=\"body\"]", "operation": "insertAfter", "value": "<!--last-->" }));
        assert!(after.text.find("<!--last-->").unwrap() > after.text.find("name=\"body\"").unwrap());

        let result = edit_mesh(json!({ "selector": "MESH", "operation": "setAttribute", "attributeName": "model", "value": "shared.rigid_model_v2" }));
        assert_eq!(result.counts["r1"], 2);
        assert_eq!(result.text.matches("shared.rigid_model_v2").count(), 2);

        let result = edit_mesh(json!({ "selector": "SLOT:has(MESH[model^=\"emp_head\"])", "operation": "setAttribute", "attributeName": "marked", "value": "1" }));
        assert!(result.text.contains("name=\"head\""));
        assert_eq!(result.counts["r1"], 1);

        let result = edit_mesh(json!({ "selector": "SLOT[name=\"tail\"]", "operation": "delete" }));
        assert_eq!(result.counts["r1"], 0);
        assert_eq!(result.text, MESH);

        // A file it cannot parse does not fail the run.
        apply("x.xml", "<a><b></a>", &[case_rule(json!({ "selector": "b", "operation": "delete" }))], "none");
    }

    #[test]
    fn several_rules_apply_in_order_and_skip_other_files() {
        use serde_json::json;
        let rules = [
            case_rule(json!({ "id": "a", "selector": "SLOT[name=\"head\"]", "operation": "delete" })),
            case_rule(json!({ "id": "b", "selector": "SLOT", "operation": "setAttribute", "attributeName": "checked", "value": "1" })),
        ];
        let result = apply("x.xml", MESH, &rules, "none");
        assert_eq!((result.counts["a"], result.counts["b"]), (1, 1));
        let other = [case_rule(json!({ "id": "a", "target": "other.xml", "selector": "SLOT", "operation": "delete" }))];
        let result = apply("x.xml", MESH, &other, "none");
        assert_eq!(result.text, MESH);
        assert!(!result.counts.contains_key("a"));
    }

    #[test]
    fn lua_rules_find_functions_fall_back_to_text_and_report_a_broken_script() {
        use serde_json::json;
        const SCRIPT: &str = "local x = 1\n\nfunction my_mod.setup(context)\n  out(\"hello\")\nend\n\nfunction other()\n  return 2\nend";
        let run = |text: &str, selector: &str, operation: &str, value: &str| {
            let rule = case_rule(json!({ "mode": "lua", "target": "s.lua", "selector": selector, "operation": operation, "value": value }));
            apply("s.lua", text, &[rule], "none")
        };
        let result = run(SCRIPT, "function my_mod.setup", "replace", "-- removed");
        assert!(result.text.contains("-- removed") && !result.text.contains("out(\"hello\")") && result.text.contains("function other()"));
        let result = run(SCRIPT, "function other", "insertBefore", "-- note\n");
        assert!(result.text.find("-- note").unwrap() < result.text.find("function other").unwrap());
        assert!(result.text.contains("out(\"hello\")"));
        assert!(run(SCRIPT, "out(\"hello\")", "replace", "out(\"goodbye\")").text.contains("out(\"goodbye\")"));
        let result = run("function broken(", "function broken", "delete", "");
        assert!(result.errors[0].contains("could not be parsed as Lua"), "{:?}", result.errors);
        assert_eq!(result.text, "function broken(");
    }

    #[test]
    fn plain_text_rules_replace_literally_or_by_regex() {
        use serde_json::json;
        let run = |text: &str, selector: &str, operation: &str, value: &str| {
            let rule = case_rule(json!({ "mode": "text", "target": "a.txt", "selector": selector, "operation": operation, "value": value }));
            apply("a.txt", text, &[rule], "none")
        };
        let result = run("one two one", "one", "replace", "1");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("1 two 1", 2));
        let result = run("a.b axb", "a.b", "replace", "found");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("found axb", 1));
        let result = run("head_12 body_34", "([a-z]+)_(\\d+)", "regexReplace", "$2:$1");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("12:head 34:body", 2));
        let result = run("model=emp_head", "model=(?<model>[a-z_]+)", "regexReplace", "[$&][$<model>][$$]");
        assert_eq!(result.text, "[model=emp_head][emp_head][$]");
        let result = run("unchanged", "[", "regexReplace", "x");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("unchanged", 0));
        assert!(result.errors[0].contains("invalid regular expression"));
    }

    #[test]
    fn insert_between_fills_the_gap_between_two_snippets() {
        use serde_json::json;
        const BOOT: &str = "-- mod bootstrap\nlocal function setup()\n  core:add_listener(\"a\", \"b\")\nend\n\n-- WHMM ANCHOR START\n-- WHMM ANCHOR END\n\nsetup()";
        let run = |text: &str, open: &str, close: &str, value: &str| {
            let rule = case_rule(json!({ "target": "boot.lua", "mode": "text", "operation": "insertBetween", "selector": open, "selectorEnd": close, "value": value }));
            apply("boot.lua", text, &[rule], "none")
        };
        let anchors = ("-- WHMM ANCHOR START", "-- WHMM ANCHOR END");
        let result = run(BOOT, anchors.0, anchors.1, "\nmy_mod.init()\n");
        assert!(result.text.contains("-- WHMM ANCHOR START\nmy_mod.init()\n\n-- WHMM ANCHOR END"));
        assert!(result.text.contains("core:add_listener(\"a\", \"b\")"));
        assert_eq!(result.counts["r1"], 1);
        assert_eq!(run("START\nexisting()\nEND", "START", "END", "\nadded()").text, "START\nadded()\nexisting()\nEND");
        let result = run("A x B  A y B", "A", "B", "!");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("A! x B  A! y B", 2));
        let result = run("START only", "START", "END", "\nmy_mod.init()\n");
        assert_eq!((result.text.as_str(), result.counts["r1"]), ("START only", 0));
        let result = run(BOOT, anchors.0, "", "x");
        assert_eq!(result.errors.len(), 1);
        assert!(result.errors[0].contains("opening and a closing snippet"), "{}", result.errors[0]);
        assert_eq!(result.text, BOOT);
    }

    #[test]
    fn skip_guards_leave_a_file_that_already_has_the_text() {
        use serde_json::json;
        let insert = |fields: serde_json::Value| {
            let mut value = json!({ "target": "boot.lua", "mode": "text", "operation": "insertAfter", "selector": "setup()", "value": "\nmy_mod.init()" });
            value.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
            case_rule(value)
        };
        let guarded = [insert(json!({ "skipIfContains": "my_mod.init()" }))];
        let already = "setup()\nmy_mod.init()";
        let result = apply("boot.lua", already, &guarded, "none");
        assert_eq!((result.text.as_str(), result.counts["r1"]), (already, 0));
        assert_eq!(result.skipped, ["r1"]);
        let first = apply("boot.lua", "setup()", &guarded, "none");
        assert_eq!(first.text, already);
        assert!(first.skipped.is_empty());
        assert_eq!(apply("boot.lua", &first.text, &guarded, "none").text, first.text);

        let unguarded = [insert(json!({}))];
        let once = apply("boot.lua", "setup()", &unguarded, "none");
        assert_ne!(apply("boot.lua", &once.text, &unguarded, "none").text, once.text);

        let chain = [insert(json!({ "id": "first" })), insert(json!({ "id": "second", "skipIfContains": "my_mod.init()" }))];
        let result = apply("boot.lua", "setup()", &chain, "none");
        assert_eq!(result.skipped, ["second"]);
        assert_eq!(result.text, already);

        // A OR (B AND C)
        let grouped = insert(json!({ "skipConditions": [{ "id": "a", "value": "A" }, { "id": "b", "value": "B", "operator": "or" }, { "id": "c", "value": "C", "operator": "and" }] }));
        for (text, expected) in [("A", true), ("B", false), ("B C", true), ("C", false)] {
            assert_eq!(matches_skip_conditions(&units(text), &grouped), expected, "{text}");
        }
        let listed = insert(json!({ "skipIfContains": "legacy", "skipConditions": [{ "id": "new", "value": "current" }] }));
        assert!(!matches_skip_conditions(&units("legacy"), &listed));
        assert!(matches_skip_conditions(&units("current"), &listed));
    }

    #[test]
    fn a_vanilla_variant_mesh_gets_a_mesh_appended_to_its_slot() {
        use serde_json::json;
        const PACK_PATH: &str = "variantmeshes\\variantmeshdefinitions\\emp_state_troops_shields_set1.variantmeshdefinition";
        const FILE: &str = "<VARIANT_MESH>\n\t<SLOT name=\"shield\">\n\t\t<VARIANT_MESH model=\"VariantMeshes/wh_variantmodels/hu1/emp/emp_props/emp_state_troops_shield_01.wsmodel\">\n\t\t\t<META_DATA>equipment</META_DATA>\n\t\t\t<META_DATA>audio_shield_type:metal</META_DATA>\n\t\t</VARIANT_MESH>\n\t\t<VARIANT_MESH model=\"VariantMeshes/wh_variantmodels/hu1/emp/emp_props/emp_state_troops_shield_05.wsmodel\">\n\t\t\t<META_DATA>equipment</META_DATA>\n\t\t\t<META_DATA>audio_shield_type:metal</META_DATA>\n\t\t</VARIANT_MESH>\n\t</SLOT>\n</VARIANT_MESH>";
        let append = |selector: &str, target: &str| {
            case_rule(json!({
                "id": "append_shields",
                "targetMatch": "path",
                "target": target,
                "selector": selector,
                "operation": "insertAfter",
                "value": "<VARIANT_MESH model=\"VariantMeshes/wh_variantmodels/hu1/emp/pj_emp_props/pj_shield_01.wsmodel\">\n\t\t\t<META_DATA>audio_shield_type:metal</META_DATA>\n\t\t</VARIANT_MESH>",
            }))
        };
        // Written with forward slashes, the way the file appears in an extracted dump.
        let forward = PACK_PATH.replace('\\', "/");
        let slot = "SLOT[name=\"shield\"] > VARIANT_MESH:last-child";
        assert!(matches_target(PACK_PATH, &append(slot, &forward)));
        assert!(matches_target(PACK_PATH, &append(slot, PACK_PATH)));
        let result = apply(PACK_PATH, FILE, &[append(slot, &forward)], "autoIndent");
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(result.counts["append_shields"], 1);
        for expected in ["pj_emp_props/pj_shield_01.wsmodel", "emp_state_troops_shield_01.wsmodel", "emp_state_troops_shield_05.wsmodel"] {
            assert!(result.text.contains(expected), "{expected}");
        }
        assert!(result.text.find("pj_shield_01.wsmodel").unwrap() < result.text.find("</SLOT>").unwrap());
        let miss = apply(PACK_PATH, FILE, &[append("SLOT[name=\"cape\"] > VARIANT_MESH:last-child", &forward)], "autoIndent");
        assert_eq!(miss.text, FILE);
        assert_eq!(miss.counts.get("append_shields").copied().unwrap_or(0), 0);
    }

    /// `test/nodeGraph/textFileFormatting.node.test.ts`.
    #[test]
    fn the_formatter_cases_of_the_typescript_suite() {
        use crate::nodes::xmlformat::{auto_indent_fragment, format_xml_document};
        let pretty = format_xml_document("<ROOT>\r\n\t<SLOT><META_DATA>audio:metal</META_DATA></SLOT>\r\n</ROOT>\r\n", true);
        assert_eq!(pretty.error, None);
        assert_eq!(pretty.text, "<ROOT>\r\n\t<SLOT>\r\n\t\t<META_DATA>audio:metal</META_DATA>\r\n\t</SLOT>\r\n</ROOT>\r\n");
        let compact = format_xml_document("<ROOT>\n  <SLOT>\n    <MESH/>\n  </SLOT>\n</ROOT>", false);
        assert_eq!((compact.text.as_str(), compact.error), ("<ROOT><SLOT><MESH/></SLOT></ROOT>", None));
        let invalid = format_xml_document("<ROOT><SLOT></ROOT>", true);
        assert_eq!(invalid.text, "<ROOT><SLOT></ROOT>");
        assert!(invalid.error.as_deref().is_some_and(|error| error.contains("invalid XML")), "{:?}", invalid.error);

        const SOURCE: &str = "<ROOT>\n  <SLOT>\n    <OLD/>\n  </SLOT>\n</ROOT>";
        let index = SOURCE.find("<OLD/>").unwrap() + "<OLD/>".len();
        let fragment = auto_indent_fragment(SOURCE, "<NEW>\n<CHILD/>\n</NEW>", index, "insertAfter");
        assert_eq!((fragment.text.as_str(), fragment.error), ("\n    <NEW>\n      <CHILD/>\n    </NEW>", None));

        let xml = |operation: &str| {
            case_rule(serde_json::json!({
                "id": "format", "target": "unit.variantmeshdefinition", "selector": "OLD",
                "operation": operation, "value": "<NEW><CHILD/></NEW>",
            }))
        };
        let indented = apply("unit.variantmeshdefinition", SOURCE, &[xml("insertAfter")], "autoIndent");
        assert!(indented.text.contains("<OLD/>\n    <NEW>\n      <CHILD/>\n    </NEW>"), "{}", indented.text);
        let compacted = apply("unit.variantmeshdefinition", SOURCE, &[xml("replace")], "compactXml");
        assert_eq!(compacted.text, "<ROOT><SLOT><NEW><CHILD/></NEW></SLOT></ROOT>");
    }
}
