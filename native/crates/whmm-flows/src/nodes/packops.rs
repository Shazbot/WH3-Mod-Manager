//! Pack File Operations (Move Or Copy Files): `executePackFileOperationsNode` and its planner
//! (`src/nodeGraph/packFileOperations.ts`).
//!
//! Given PackFiles the node plans the rules per pack (packs lowest priority first, so the winning pack's file is written
//! last), skips a pack no rule touches, and hands on raw file entries that stand in for the pack they were copied from
//! (`replacesSourcePackPath`). Given a TableSelection it renames and drops the entries already in the graph.
//!
//! Hazards replicated on purpose:
//! * rules are objects with a truthy `target`; their `id` is a property key, so rules with the same (or no) id share one
//!   match count; `operation` other than `delete`, `move` and `rename` copies; `overwrite` only means something as `false`;
//! * `targetMatch`: `input` matches everything, `regex` tests the path as it is (flag `i`), `name` the last segment, anything
//!   else the whole path (slashes and case normalised); a blank target matches nothing; a target or destination that is
//!   not a string throws the `.trim is not a function` TypeError (a failed node for a TableSelection, a skipped pack for
//!   PackFiles: the pack body is inside a `try`);
//! * `$0`..`$9` in a regex rule's destination take the captures of the first match, an absent group leaves `$n` as it is;
//! * a delete also sees what earlier rules produced; a rule whose destination is already taken, or exists in the pack and
//!   is not removed, is skipped when `overwrite` is `false` (`Left '<path>' as it was`);
//! * the copy of a pack lists every file it keeps, so a pack whose rules matched nothing is left alone;
//! * above 512 MB of payload the node fails with TypeScript's text; a pack that cannot be read or decompressed is skipped;
//! * manual runs show the non-required "matched nothing" warnings (D-B2); a launch hides them unless `required`;
//! * the TableSelection route returns no warnings.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use regress::{Flags, Regex};
use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::Json;
use crate::model::NodeResult;
use crate::nodes::{config_field, get_node_config};
use crate::paths::join;
use crate::tables::{pack_index, EntryOutput, PackedTable, TableEntry};

const MAX_PACK_COPY_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Copy,
    Move,
    Rename,
    Delete,
}

struct Rule<'a> {
    /// The property key `matchCountByRuleId[rule.id]` uses.
    id: String,
    operation: Operation,
    target_match: Option<&'a str>,
    target: &'a Json,
    destination: Option<&'a Json>,
    overwrite_false: bool,
    required: bool,
    /// `new RegExp(rule.target, "i")`, compiled when first needed (`None`: it does not compile).
    regex: std::cell::OnceCell<Option<Regex>>,
}

impl<'a> Rule<'a> {
    fn parse(rule: &'a Json) -> Option<Self> {
        let target = rule.get("target").filter(|target| target.is_truthy())?;
        let text = |key: &str| rule.get(key).and_then(Json::as_str);
        Some(Rule {
            id: rule.get("id").map_or_else(|| "undefined".to_string(), Json::to_js_string),
            operation: match text("operation") {
                Some("delete") => Operation::Delete,
                Some("move") => Operation::Move,
                Some("rename") => Operation::Rename,
                _ => Operation::Copy,
            },
            target_match: text("targetMatch"),
            target,
            destination: rule.get("destination"),
            overwrite_false: matches!(rule.get("overwrite"), Some(Json::Bool(false))),
            required: rule.get("required").is_some_and(Json::is_truthy),
            regex: std::cell::OnceCell::new(),
        })
    }

    fn regex(&self) -> Option<&Regex> {
        self.regex
            .get_or_init(|| {
                let units: Vec<u32> = self.target.as_str()?.encode_utf16().map(u32::from).collect();
                Regex::from_unicode(units.into_iter(), Flags { icase: true, ..Flags::default() }).ok()
            })
            .as_ref()
    }
}

/// `(<expression> || "").trim()` when the value is not a string: V8's TypeError.
fn trimmed<'a>(value: &'a Json, expression: &str) -> Result<&'a str, String> {
    match value {
        Json::Str(text) => Ok(js_trim(text)),
        _ => Err(format!("{expression}.trim is not a function")),
    }
}

fn normalize_path(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

fn split_path(path: &str) -> (String, String) {
    let normalized = path.replace('/', "\\");
    match normalized.rfind('\\') {
        None => (String::new(), normalized),
        Some(at) => (normalized[..at].to_string(), normalized[at + 1..].to_string()),
    }
}

/// `matchesTextFileTarget`.
fn matches_target(path: &str, rule: &Rule) -> Result<bool, String> {
    if rule.target_match == Some("input") {
        return Ok(true);
    }
    let target = trimmed(rule.target, "(rule.target || \"\")")?;
    if target.is_empty() {
        return Ok(false);
    }
    match rule.target_match {
        Some("regex") => {
            let Some(regex) = rule.regex() else { return Ok(false) };
            let units: Vec<u16> = path.encode_utf16().collect();
            Ok(regex.find_from_ucs2(&units, 0).next().is_some())
        }
        Some("name") => Ok(normalize_path(path).rsplit('\\').next().unwrap_or("") == normalize_path(target)),
        _ => Ok(normalize_path(path) == normalize_path(target)),
    }
}

/// `resolvePackFileDestination`.
fn resolve_destination(source: &str, rule: &Rule) -> Result<Option<String>, String> {
    let destination = match rule.destination {
        None | Some(Json::Null) => "",
        Some(value) => trimmed(value, "(rule.destination ?? \"\")")?,
    };
    if destination.is_empty() {
        return Ok(None);
    }
    let (dir, name) = split_path(source);
    let mut resolved = destination.replace('/', "\\").replace("{name}", &name).replace("{dir}", &dir);
    if rule.target_match == Some("regex") {
        if let Some(regex) = rule.regex() {
            let units: Vec<u16> = source.encode_utf16().collect();
            if let Some(found) = regex.find_from_ucs2(&units, 0).next() {
                let capture = |index: usize| -> Option<String> {
                    let range = if index == 0 { Some(found.range()) } else { found.captures.get(index - 1).cloned().flatten() };
                    range.map(|range| String::from_utf16_lossy(&units[range]))
                };
                let mut out = String::new();
                let mut chars = resolved.chars().peekable();
                while let Some(ch) = chars.next() {
                    if ch == '$' {
                        if let Some(digit) = chars.peek().and_then(|next| next.to_digit(10)).filter(|_| chars.peek().is_some_and(char::is_ascii_digit)) {
                            chars.next();
                            match capture(digit as usize) {
                                Some(text) => out.push_str(&text),
                                None => {
                                    out.push('$');
                                    out.push(char::from_digit(digit, 10).unwrap_or('0'));
                                }
                            }
                            continue;
                        }
                    }
                    out.push(ch);
                }
                resolved = out;
            }
        }
    }
    if rule.operation == Operation::Rename {
        let renamed = split_path(&resolved).1;
        return Ok(Some(if dir.is_empty() { renamed } else { format!("{dir}\\{renamed}") }));
    }
    Ok(Some(resolved))
}

struct PlanEntry {
    source: String,
    target: String,
}

struct Plan {
    entries: Vec<PlanEntry>,
    removed: HashSet<String>,
    match_counts: HashMap<String, usize>,
    skipped_overwrites: Vec<String>,
}

/// `planPackFileOperations`.
fn plan_operations(file_paths: &[String], rules: &[Rule]) -> Result<Plan, String> {
    // `entryByTarget`: a Map keeps the place of a key set again and loses it when the key is deleted.
    let mut slots: Vec<Option<PlanEntry>> = Vec::new();
    let mut slot_of: HashMap<String, usize> = HashMap::new();
    let mut removed: HashSet<String> = HashSet::new();
    let mut match_counts: HashMap<String, usize> = HashMap::new();
    let mut skipped: Vec<String> = Vec::new();
    let existing: HashSet<String> = file_paths.iter().map(|path| lower(path)).collect();

    for rule in rules {
        match_counts.entry(rule.id.clone()).or_insert(0);
        let candidates: Vec<String> = if rule.operation == Operation::Delete {
            let mut all: Vec<String> = file_paths.to_vec();
            let mut seen: HashSet<&str> = file_paths.iter().map(String::as_str).collect();
            let produced: Vec<&String> = slots.iter().flatten().map(|entry| &entry.target).collect();
            let extra: Vec<String> = produced.into_iter().filter(|key| seen.insert(key.as_str())).cloned().collect();
            all.extend(extra);
            all
        } else {
            file_paths.to_vec()
        };
        for source in &candidates {
            if !matches_target(source, rule)? {
                continue;
            }
            if rule.operation == Operation::Delete {
                *match_counts.entry(rule.id.clone()).or_insert(0) += 1;
                removed.insert(source.clone());
                if let Some(slot) = slot_of.remove(source) {
                    slots[slot] = None;
                }
                continue;
            }
            let Some(target) = resolve_destination(source, rule)? else { continue };
            if target == *source {
                continue;
            }
            let would_overwrite = slot_of.contains_key(&target) || (existing.contains(&lower(&target)) && !removed.contains(&target));
            if would_overwrite && rule.overwrite_false {
                skipped.push(target);
                continue;
            }
            *match_counts.entry(rule.id.clone()).or_insert(0) += 1;
            let entry = PlanEntry { source: source.clone(), target: target.clone() };
            match slot_of.get(&target) {
                Some(&slot) => slots[slot] = Some(entry),
                None => {
                    slot_of.insert(target, slots.len());
                    slots.push(Some(entry));
                }
            }
            if matches!(rule.operation, Operation::Move | Operation::Rename) {
                removed.insert(source.clone());
            }
        }
    }
    Ok(Plan { entries: slots.into_iter().flatten().collect(), removed, match_counts, skipped_overwrites: skipped })
}

/// `planPackCopy`: (target, source) pairs, the files the pack keeps first.
fn plan_pack_copy(all_names: &[String], plan: &Plan) -> Vec<(String, String)> {
    let produced: HashSet<&str> = plan.entries.iter().map(|entry| entry.target.as_str()).collect();
    let mut copies: Vec<(String, String)> = all_names
        .iter()
        .filter(|name| !plan.removed.contains(*name) && !produced.contains(name.as_str()))
        .map(|name| (name.clone(), name.clone()))
        .collect();
    copies.extend(plan.entries.iter().map(|entry| (entry.target.clone(), entry.source.clone())));
    copies
}

/// `buildFlowPackPriority`: vanilla packs that exist (manifest order), then the mods in load order; path to rank.
pub(crate) fn pack_priority(ctx: &FlowContext) -> HashMap<String, usize> {
    let mut ranks = HashMap::new();
    let mut next = 0;
    let folder = &ctx.env.data_folder;
    if !folder.is_empty() {
        for name in &ctx.env.app_data.all_vanilla_pack_names {
            let path = join(folder, name);
            if std::path::Path::new(&path).exists() {
                ranks.insert(path, next);
                next += 1;
            }
        }
    }
    for path in &ctx.env.mod_load_order {
        ranks.insert(path.clone(), next);
        next += 1;
    }
    ranks
}

pub(crate) fn raw_entry(name: &str, source_name: &str, source_path: &str, bytes: Arc<Vec<u8>>, replaces: Option<String>) -> Arc<TableEntry> {
    let table = PackedTable {
        name: name.to_string(),
        file_size: bytes.len() as u32,
        start_pos: 0,
        is_compressed: false,
        guid: None,
        version: None,
        db_preamble: None,
        read_only: false,
        parse_error: None,
        table_schema: None,
        rows: None,
        tail: Vec::new(),
        hand_built: true,
        payload: None,
        raw: Some(bytes),
        entry_count: None,
    };
    Arc::new(TableEntry {
        name: name.to_string(),
        file_name: name.to_string(),
        source_name: source_name.to_string(),
        source_path: source_path.to_string(),
        table: Arc::new(table),
        adjusted: None,
        output: Some(EntryOutput { file_name: Some(name.to_string()), replaces_source_pack_path: replaces, ..EntryOutput::default() }),
    })
}

/// `executePackFileOperationsNode`.
pub fn pack_file_operations(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Result<NodeResult<FlowData>, String> {
    let parsed = get_node_config(call.config, call.text_value).filter(Json::is_truthy);
    let Some(parsed) = parsed.map(Some) else { return Ok(NodeResult::failure("Invalid node configuration")) };
    let rule_values: Vec<&Json> = match config_field(&parsed, "fileOperations") {
        None => Vec::new(),
        Some(value) if !value.is_truthy() => Vec::new(),
        Some(Json::Arr(items)) => items.iter().collect(),
        Some(_) => return Err("(parsed.fileOperations || []).filter is not a function".to_string()),
    };
    let rules: Vec<Rule> = rule_values.into_iter().filter_map(Rule::parse).collect();
    let unattended = !ctx.is_manual_run;
    let report_rules = |counts: &HashMap<String, usize>, warnings: &mut Vec<String>| {
        for rule in &rules {
            if counts.get(&rule.id).copied().unwrap_or(0) > 0 || (unattended && !rule.required) {
                continue;
            }
            warnings.push(format!("Rule targeting '{}' matched nothing", rule.target.to_js_string()));
        }
    };

    match call.input.one().cloned() {
        Some(FlowData::Tables(input)) => {
            let path_of = |entry: &TableEntry| entry.output.as_ref().and_then(|output| output.file_name.clone()).filter(|name| !name.is_empty()).unwrap_or_else(|| entry.name.clone());
            let paths: Vec<String> = input.tables.iter().map(|entry| path_of(entry)).collect();
            let plan = plan_operations(&paths, &rules)?;
            let mut source_by_path: HashMap<String, Arc<TableEntry>> = HashMap::new();
            for (path, entry) in paths.iter().zip(&input.tables) {
                source_by_path.insert(path.clone(), Arc::clone(entry));
            }
            let mut out: Vec<Arc<TableEntry>> = Vec::new();
            for (path, entry) in paths.iter().zip(&input.tables) {
                if !plan.removed.contains(path) {
                    out.push(Arc::clone(entry));
                }
            }
            for entry in &plan.entries {
                let Some(source) = source_by_path.get(&entry.source) else { continue };
                out.push(Arc::new(TableEntry {
                    name: entry.target.clone(),
                    file_name: source.file_name.clone(),
                    source_name: source.source_name.clone(),
                    source_path: source.source_path.clone(),
                    table: Arc::clone(&source.table),
                    adjusted: source.adjusted.clone(),
                    output: Some(EntryOutput {
                        file_name: Some(entry.target.clone()),
                        replaces_source_pack_path: source.output.as_ref().and_then(|output| output.replaces_source_pack_path.clone()),
                        output_path_prefix: source.output.as_ref().and_then(|output| output.output_path_prefix.clone()),
                        output_path_suffix: source.output.as_ref().and_then(|output| output.output_path_suffix.clone()),
                    }),
                }));
            }
            Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables: out, source_files: input.source_files.clone() })))))
        }
        Some(FlowData::Json(input)) if input.get("type").and_then(Json::as_str) == Some("PackFiles") => {
            let files: Vec<Json> = input.get("files").and_then(Json::as_arr).cloned().unwrap_or_default();
            let ranks = pack_priority(ctx);
            let rank_of = |file: &Json| file.get("path").and_then(Json::as_str).and_then(|path| ranks.get(path)).map_or(-1, |rank| *rank as i64);
            let mut ordered: Vec<&Json> = files.iter().collect();
            ordered.sort_by_key(|file| rank_of(file));

            let mut warnings: Vec<String> = Vec::new();
            let mut totals: HashMap<String, usize> = HashMap::new();
            let mut tables: Vec<Arc<TableEntry>> = Vec::new();
            for pack in ordered {
                if !pack.get("loaded").is_some_and(Json::is_truthy) {
                    continue;
                }
                let name = pack.get("name").and_then(Json::as_str).unwrap_or("");
                if ctx.env.app_data.all_vanilla_pack_names.iter().any(|vanilla| vanilla == name) {
                    continue;
                }
                let Some(pack_path) = pack.get("path").and_then(Json::as_str) else { continue };
                let Ok(index) = pack_index(ctx, pack_path) else { continue };
                let names: Vec<String> = index.files.iter().map(|file| file.name.clone()).collect();
                let Ok(plan) = plan_operations(&names, &rules) else { continue };
                for (id, count) in &plan.match_counts {
                    *totals.entry(id.clone()).or_insert(0) += count;
                }
                for skipped in &plan.skipped_overwrites {
                    warnings.push(format!("Left '{skipped}' as it was"));
                }
                if plan.entries.is_empty() && plan.removed.is_empty() {
                    continue;
                }
                let copies = plan_pack_copy(&names, &plan);
                let to_read: HashSet<&str> = copies.iter().map(|(_, source)| source.as_str()).collect();
                let bytes: u64 = index.files.iter().filter(|file| to_read.contains(file.name.as_str())).map(|file| u64::from(file.file_size)).sum();
                if bytes > MAX_PACK_COPY_BYTES {
                    return Ok(NodeResult::failure(format!(
                        "Copying {} would carry {}MB into the output pack, above the {}MB limit. Point this node at the pack you are changing rather than at every enabled mod.",
                        name,
                        (bytes as f64 / 1024.0 / 1024.0).round(),
                        MAX_PACK_COPY_BYTES / 1024 / 1024
                    )));
                }
                let mut buffers: HashMap<&str, Arc<Vec<u8>>> = HashMap::new();
                let mut unreadable = false;
                for source in &to_read {
                    match index.payload_of(source) {
                        Ok(bytes) => {
                            buffers.insert(source, Arc::new(bytes));
                        }
                        Err(_) => {
                            unreadable = true;
                            break;
                        }
                    }
                }
                if unreadable {
                    continue;
                }
                for (target, source) in &copies {
                    let Some(buffer) = buffers.get(source.as_str()) else {
                        warnings.push(format!("No content for '{source}'"));
                        continue;
                    };
                    tables.push(raw_entry(target, &index.name, &index.path, Arc::clone(buffer), Some(pack_path.to_string())));
                }
            }
            report_rules(&totals, &mut warnings);
            let mut result = NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: files }))));
            if !warnings.is_empty() {
                result.warnings = Some(warnings);
            }
            Ok(result)
        }
        _ => Ok(NodeResult::failure("Invalid input: Expected PackFiles or TableSelection data")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(json: &str) -> (Json, ()) {
        (Json::parse(json).unwrap(), ())
    }

    fn plan(paths: &[&str], json: &str) -> Result<Plan, String> {
        let (parsed, _) = rules(json);
        let rules: Vec<Rule> = parsed.as_arr().unwrap().iter().filter_map(Rule::parse).collect();
        plan_operations(&paths.iter().map(|path| path.to_string()).collect::<Vec<_>>(), &rules)
    }

    fn pairs(plan: &Plan) -> Vec<(String, String)> {
        plan.entries.iter().map(|entry| (entry.source.clone(), entry.target.clone())).collect()
    }

    #[test]
    fn regex_captures_fill_dollar_digits_and_leave_absent_ones() {
        let result = plan(&["x\\Foo.lua"], r#"[{"id":"r","operation":"copy","targetMatch":"regex","target":"(\\w+)\\.(lua)","destination":"{dir}\\$2\\$1_$3_$0_$$1"}]"#).unwrap();
        assert_eq!(pairs(&result), vec![("x\\Foo.lua".to_string(), "x\\lua\\Foo_$3_Foo.lua_$Foo".to_string())]);
        // A rename keeps the folder, whatever the destination says.
        let renamed = plan(&["x\\y\\a.lua"], r#"[{"id":"r","operation":"rename","targetMatch":"name","target":"a.lua","destination":"q\\b.lua"}]"#).unwrap();
        assert_eq!(pairs(&renamed), vec![("x\\y\\a.lua".to_string(), "x\\y\\b.lua".to_string())]);
        assert!(renamed.removed.contains("x\\y\\a.lua"));
    }

    #[test]
    fn a_later_destination_replaces_an_earlier_one_in_place_and_a_delete_sees_it() {
        let result = plan(
            &["a", "b", "c"],
            r#"[{"id":"1","operation":"copy","targetMatch":"path","target":"a","destination":"x"},
                {"id":"2","operation":"copy","targetMatch":"path","target":"b","destination":"y"},
                {"id":"3","operation":"copy","targetMatch":"path","target":"c","destination":"x"},
                {"id":"4","operation":"copy","targetMatch":"path","target":"a","destination":"b","overwrite":false},
                {"id":"5","operation":"delete","targetMatch":"path","target":"y"}]"#,
        )
        .unwrap();
        assert_eq!(pairs(&result), vec![("c".to_string(), "x".to_string())]);
        assert_eq!(result.skipped_overwrites, vec!["b".to_string()]);
        assert_eq!(result.match_counts.get("5"), Some(&1));
        assert_eq!(result.match_counts.get("4"), Some(&0));
        // A destination that exists but was moved away by an earlier rule is free, even with `overwrite: false`.
        let freed = plan(
            &["a", "b"],
            r#"[{"id":"1","operation":"move","targetMatch":"path","target":"b","destination":"c"},
                {"id":"2","operation":"copy","targetMatch":"path","target":"a","destination":"b","overwrite":false}]"#,
        )
        .unwrap();
        assert_eq!(pairs(&freed), vec![("b".to_string(), "c".to_string()), ("a".to_string(), "b".to_string())]);
        assert!(freed.skipped_overwrites.is_empty());
    }

    #[test]
    fn a_target_that_is_not_text_throws_the_typescript_error() {
        let error = plan(&["a"], r#"[{"id":"1","operation":"copy","target":5,"destination":"b"}]"#).err().unwrap();
        assert_eq!(error, "(rule.target || \"\").trim is not a function");
        let error = plan(&["a"], r#"[{"id":"1","operation":"copy","target":"a","destination":5}]"#).err().unwrap();
        assert_eq!(error, "(rule.destination ?? \"\").trim is not a function");
        // `input` needs no target text.
        assert!(plan(&["a"], r#"[{"id":"1","operation":"delete","targetMatch":"input","target":5}]"#).is_ok());
    }
}
