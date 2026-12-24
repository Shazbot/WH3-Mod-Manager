//! Deep Clone: `executeDeepCloneNode` (`nodeExecutor.ts`) and its engine `executeDeepClonePlan` (`flowDeepClone.ts`).
//!
//! This is not the DB Clone of the viewer (`whmm-backend::db_clone`, a port of `DBClone.ts`): that one rewrites a
//! flat tree the dialog built, this one walks a plan (variants, column overrides, `{original}`/`{selfOriginal}`
//! templates, key-addressed art) the flow node carries, so the two share data (the reference graph), not code.
//!
//! The reference graph and the numeric id table come from TypeScript (`deepCloneReferences` on the request): they are
//! built lazily and cached per process there, and the node must see exactly what TypeScript saw.
//!
//! Hazards replicated on purpose:
//! * a name template, an override value or a prefix goes through `String#replace` with a replacement string, so a `$&`
//!   or `$$` in a key is expanded (`replace_literal_with_pattern`); an empty template means `{original}{variant}`;
//! * ids of synthetic numeric columns are `Math.floor(Math.random() * max)`, drawn from the injected stream in the
//!   order TypeScript draws them (per collected row, after every other rewrite of that row);
//! * a row is collected once per pass by its whole-row identity, the walk's copy gets its key renamed and an
//!   auto-followed copy keeps its own key, so rows that would override the original are skipped with a warning;
//! * rows are emitted once by their cloned values; the output table is `{...firstInputTable, name, file_size: 0,
//!   start_pos: 0, tableSchema, schemaFields, version, entryCount}` (so a partial first input table makes every output
//!   partial, and Save Changes refuses it);
//! * the vanilla locale pack's text wins over a mod's, a falsy text is skipped, locs of a partial search-pack file are
//!   recorded as partial reads;
//! * art is found by name in the input packs first, then in the vanilla pack index; a missing pack is a warning only.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::formula::evaluate_formula;
use crate::js_coerce::{expand_replacement, replace_literal_with_pattern, to_number};
use crate::json::{obj, Json, JsonObject};
use crate::model::NodeResult;
use crate::nodes::reference::source_files_with_base;
use crate::nodes::tableops::{schema_of, schema_with};
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::paths::join;
use crate::tables::{
    get_table_files_for_pack_and_tables, narrow_files_to_packs_with_tables, pack_index, vanilla_files_under_prefix, EntryOutput, PackedTable,
    RowCell, SchemaVersion, SynthCell, TableEntry,
};
use crate::taint::PartialSource;
use crate::type_to_buffer::type_to_buffer;

const MAX_VARIANTS: usize = 2000;
const MAX_ROWS: usize = 200_000;
const MAX_MASKS: usize = 64;
const MAX_RANGE_VALUES: usize = 2000;
const TABLES_TO_IGNORE: [&str; 3] = [
    "main_unit_ownership_content_pack_junctions_tables",
    "allied_recruitment_core_units_tables",
    "agent_subtype_ownership_content_pack_junctions_tables",
];

type Res<T> = Result<T, String>;

// ---------------------------------------------------------------------------------------------------------------
// The plan

#[derive(Clone, Debug)]
struct TreeNode {
    table: String,
    key_column: String,
    link_column: String,
    forward: bool,
    selected: bool,
    name_template: String,
    children: Vec<TreeNode>,
}

fn text_of(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => String::new(),
        Some(value) => value.to_js_string(),
    }
}

fn truthy_text(value: Option<&Json>) -> String {
    value.filter(|value| value.is_truthy()).map(Json::to_js_string).unwrap_or_default()
}

impl TreeNode {
    fn parse(value: &Json) -> TreeNode {
        TreeNode {
            table: text_of(value.get("table")),
            key_column: truthy_text(value.get("keyColumn")),
            link_column: text_of(value.get("linkColumn")),
            forward: value.get("direction").and_then(Json::as_str) == Some("forward"),
            selected: value.get("selected").is_some_and(Json::is_truthy),
            name_template: truthy_text(value.get("nameTemplate")),
            children: value.get("children").and_then(Json::as_arr).map(|items| items.iter().map(TreeNode::parse).collect()).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug)]
struct Override {
    table: Option<String>,
    column: Option<String>,
    value: String,
}

impl Override {
    fn parse(value: &Json) -> Override {
        Override {
            table: value.get("table").and_then(Json::as_str).map(str::to_string),
            column: value.get("column").and_then(Json::as_str).map(str::to_string),
            value: text_of(value.get("value")),
        }
    }
}

struct Variant {
    suffix: String,
    overrides: Vec<Override>,
}

struct Plan {
    tree: TreeNode,
    name_template: String,
    use_prefix: bool,
    prefix: String,
    axes: Vec<Json>,
    overrides: Vec<Override>,
    generate_loc: bool,
    auto_follow: bool,
}

/// `Number(value)` of a config field (`undefined` is NaN).
fn js_number(value: Option<&Json>) -> f64 {
    match value {
        None => f64::NAN,
        Some(value) => to_number(Some(value)),
    }
}

/// `expandRangeAxis`.
fn expand_range_axis(axis: &Json) -> Vec<(String, Vec<Override>)> {
    let blank = |value: Option<&Json>| value.is_none() || matches!(value, Some(Json::Str(text)) if text.is_empty());
    let start = if blank(axis.get("rangeStart")) { 1.0 } else { js_number(axis.get("rangeStart")) };
    let end = js_number(axis.get("rangeEnd"));
    let step = if blank(axis.get("rangeStep")) { 1.0 } else { js_number(axis.get("rangeStep")) };
    if !start.is_finite() || !end.is_finite() || !step.is_finite() || step == 0.0 {
        return Vec::new();
    }
    if if step > 0.0 { end < start } else { end > start } {
        return Vec::new();
    }
    let pattern = truthy_text(axis.get("rangeSuffix"));
    let pattern = if pattern.is_empty() { "_{n}".to_string() } else { pattern };
    let range_overrides: Vec<Override> = axis.get("rangeOverrides").and_then(Json::as_arr).map(|items| items.iter().map(Override::parse).collect()).unwrap_or_default();
    let mut values = Vec::new();
    let mut counter = start;
    while if step > 0.0 { counter <= end } else { counter >= end } {
        let counter_text = Json::Num(counter).to_js_string();
        let overrides = range_overrides.iter().map(|item| Override { value: item.value.replace("{n}", &counter_text), ..item.clone() }).collect();
        values.push((pattern.replace("{n}", &counter_text), overrides));
        if values.len() > MAX_RANGE_VALUES {
            break;
        }
        counter += step;
    }
    values
}

/// `expandVariants`.
fn expand_variants(axes: &[Json]) -> Vec<Variant> {
    let mut variants = vec![Variant { suffix: String::new(), overrides: Vec::new() }];
    for axis in axes {
        let values: Vec<(String, Vec<Override>)> = if axis.get("kind").and_then(Json::as_str) == Some("range") {
            expand_range_axis(axis)
        } else {
            axis.get("values")
                .and_then(Json::as_arr)
                .map(|items| {
                    items
                        .iter()
                        .filter(|value| value.is_truthy())
                        .map(|value| {
                            let overrides = value.get("overrides").and_then(Json::as_arr).map(|items| items.iter().map(Override::parse).collect()).unwrap_or_default();
                            (text_of(value.get("suffix")), overrides)
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        if values.is_empty() {
            continue;
        }
        let mut expanded = Vec::new();
        for variant in &variants {
            for (suffix, overrides) in &values {
                let mut all = variant.overrides.clone();
                all.extend(overrides.iter().cloned());
                expanded.push(Variant { suffix: format!("{}{suffix}", variant.suffix), overrides: all });
            }
        }
        variants = expanded;
    }
    variants
}

/// `applyNameTemplate`: `String#replace` with a replacement string, three times in a row.
fn apply_name_template(template: &str, original: &str, self_original: &str, variant: &str) -> String {
    let template = if template.is_empty() { "{original}{variant}" } else { template };
    let step = replace_literal_with_pattern(template, "{original}", original);
    let step = replace_literal_with_pattern(&step, "{selfOriginal}", self_original);
    replace_literal_with_pattern(&step, "{variant}", variant)
}

fn apply_prefix(name: String, prefix: &str, enabled: bool) -> String {
    if !enabled || prefix.is_empty() || name.starts_with(prefix) {
        name
    } else {
        format!("{prefix}{name}")
    }
}

/// `toBareTableName`.
fn bare_name(name: &str) -> String {
    let stripped = name.strip_prefix("db\\").unwrap_or(name);
    stripped.split('\\').next().unwrap_or("").to_string()
}

/// `collectPlannedTables`.
fn collect_planned(node: &TreeNode, reverse: &Json, ignored: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    fn walk(node: &TreeNode, reverse: &Json, ignored: &dyn Fn(&str) -> bool, tables: &mut Vec<String>) {
        let bare = bare_name(&node.table);
        if !tables.contains(&bare) {
            tables.push(bare.clone());
        }
        if !node.key_column.is_empty() {
            let pairs = reverse.get(&bare).and_then(|columns| columns.get(&node.key_column)).and_then(Json::as_arr);
            for pair in pairs.into_iter().flatten() {
                let Some(referencing) = pair.as_arr().and_then(|pair| pair.first()).and_then(Json::as_str) else { continue };
                if !ignored(referencing) && !tables.iter().any(|table| table == referencing) {
                    tables.push(referencing.to_string());
                }
            }
        }
        for child in &node.children {
            if child.selected {
                walk(child, reverse, ignored, tables);
            }
        }
    }
    walk(node, reverse, ignored, &mut tables);
    tables
}

/// `findTemplatesMissingVariant`.
fn templates_missing_variant(node: &TreeNode, template: &str) -> Vec<String> {
    let mut tables: Vec<String> = Vec::new();
    fn walk(node: &TreeNode, template: &str, tables: &mut Vec<String>) {
        if !node.key_column.is_empty() {
            let used = if !node.name_template.is_empty() {
                node.name_template.as_str()
            } else if !template.is_empty() {
                template
            } else {
                "{original}{variant}"
            };
            if !used.contains("{variant}") && !tables.contains(&node.table) {
                tables.push(node.table.clone());
            }
        }
        for child in &node.children {
            if child.selected {
                walk(child, template, tables);
            }
        }
    }
    walk(node, template, &mut tables);
    tables
}

// ---------------------------------------------------------------------------------------------------------------
// Files, rows and cells

struct LoadedFile {
    table: Arc<PackedTable>,
}

type Row<'a> = &'a [RowCell];

/// `row.find(cell => cell.name == column)?.resolvedKeyValue`.
fn cell_value(table: &PackedTable, row: Row, column: &str) -> Option<String> {
    match table.find_cell(row, column)? {
        RowCell::Synth(cell) => cell.0.get("resolvedKeyValue").filter(|value| !matches!(value, Json::Null)).map(Json::to_js_string),
        typed => Some(table.resolved(typed)),
    }
}

fn cell_text(table: &PackedTable, cell: &RowCell) -> String {
    match cell {
        RowCell::Synth(cell) => cell.resolved_text(),
        typed => table.resolved(typed),
    }
}

/// `getRowIdentity`.
fn row_identity(table: &PackedTable, row: Row) -> String {
    row.iter().map(|cell| cell_text(table, cell)).collect::<Vec<_>>().join("\u{1}")
}

fn rename_key(table: &str, column: &str, value: &str) -> String {
    format!("{table}|{column}|{value}")
}

fn schema_fields(schema: &SchemaVersion) -> Vec<&Json> {
    schema.json.get("fields").and_then(Json::as_arr).map(|fields| fields.iter().collect()).unwrap_or_default()
}

fn field_name(field: &Json) -> String {
    text_of(field.get("name"))
}

fn field_type(field: &Json) -> String {
    text_of(field.get("field_type"))
}

fn is_numeric_type(field_type: &str) -> bool {
    matches!(field_type, "I16" | "I32" | "I64" | "F32" | "F64")
}

/// `parseFilenameRelativePaths`.
fn parse_filename_paths(field: &Json) -> Vec<String> {
    match field.get("filename_relative_path") {
        Some(Json::Str(text)) if !text.trim().is_empty() => {
            text.split(';').map(|pattern| pattern.trim().replace('/', "\\")).filter(|pattern| !pattern.is_empty()).collect()
        }
        _ => Vec::new(),
    }
}

/// `pattern.replace("%", value)` (first occurrence, replacement patterns expanded).
fn replace_first_percent(pattern: &str, value: &str) -> String {
    match pattern.find('%') {
        None => pattern.to_string(),
        Some(at) => format!("{}{}{}", &pattern[..at], expand_replacement(value, "%", &pattern[..at], &pattern[at + 1..]), &pattern[at + 1..]),
    }
}

/// `.replace(/\*.*$/, "")`: from the first `*` whose rest holds no line terminator.
fn cut_at_star(text: &str) -> String {
    for (at, ch) in text.char_indices() {
        if ch == '*' && !text[at + 1..].contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
            return text[..at].to_string();
        }
    }
    text.to_string()
}

/// `/^(.*_mask)(\d+)(\..*)$/` on a pattern: (prefix up to `_mask`, number, extension from the dot).
fn mask_match(pattern: &str) -> Option<(String, usize, String)> {
    if pattern.contains(['\n', '\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let mut from = pattern.len();
    while let Some(at) = pattern[..from].rfind("_mask") {
        let digits_start = at + "_mask".len();
        let digits_len = pattern[digits_start..].chars().take_while(char::is_ascii_digit).count();
        let after = digits_start + digits_len;
        if digits_len > 0 && pattern[after..].starts_with('.') {
            let number = pattern[digits_start..after].parse::<usize>().unwrap_or(usize::MAX);
            return Some((pattern[..digits_start].to_string(), number, pattern[after..].to_string()));
        }
        from = at;
    }
    None
}

// ---------------------------------------------------------------------------------------------------------------
// The engine

struct Art {
    names: Vec<(String, String)>,
    index: HashMap<String, usize>,
}

impl Art {
    fn has(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }
    fn list(&self, prefix: &str) -> Vec<String> {
        self.names.iter().filter(|(name, _)| name.starts_with(prefix)).map(|(name, _)| name.clone()).collect()
    }
}

/// Cloned rows with the file and row they came from.
type ClonedRows = Vec<(Vec<RowCell>, Arc<LoadedFile>, usize)>;

struct Collected {
    table_name: String,
    file: Arc<LoadedFile>,
    row: usize,
}

struct OutputTable {
    table_name: String,
    schema: Arc<SchemaVersion>,
    version: Option<i32>,
    rows: Vec<Vec<RowCell>>,
}

struct Engine<'a, 'b> {
    ctx: &'a mut FlowContext,
    call: &'a mut NodeCall<'b, FlowData>,
    search_packs: Vec<Json>,
    loaded: HashMap<String, Vec<Arc<LoadedFile>>>,
    memo: HashMap<String, Vec<Arc<LoadedFile>>>,
    column_values: HashMap<String, HashSet<String>>,
    generated_ids: HashMap<String, HashSet<String>>,
    warnings: Vec<String>,
    collisions: Vec<String>,
    refs: Json,
    art: Option<Art>,
    file_copies: Vec<(String, String)>,
    copy_targets: HashSet<String>,
    loc_lookups: Vec<HashMap<String, String>>,
}

impl Engine<'_, '_> {
    /// The node's `readTablesFromPacks`.
    fn read_tables_from_packs(&mut self, bare_names: &[String]) {
        if bare_names.is_empty() {
            return;
        }
        let search_names: Vec<String> = bare_names.iter().map(|name| format!("db\\{name}")).collect();
        for name in bare_names {
            self.loaded.entry(name.clone()).or_default();
        }
        let narrowed = narrow_files_to_packs_with_tables(self.ctx, &self.search_packs, &search_names);
        for pack in narrowed {
            if !pack.get("loaded").is_some_and(Json::is_truthy) {
                continue;
            }
            let Some(path) = pack.get("path").and_then(Json::as_str) else { continue };
            let Ok((_, _, matching)) = get_table_files_for_pack_and_tables(self.ctx, self.call.scope, path, &search_names) else { continue };
            for (index, name) in bare_names.iter().enumerate() {
                for table in matching.get(index).into_iter().flatten() {
                    if !table.has_schema_rows() {
                        continue;
                    }
                    let file = Arc::new(LoadedFile { table: Arc::clone(table) });
                    self.loaded.entry(name.clone()).or_default().push(file);
                }
            }
        }
    }

    /// The engine's `loadTable` over the node's: memoised by the raw name, read by the bare one.
    fn load_table(&mut self, name: &str) -> Vec<Arc<LoadedFile>> {
        if let Some(found) = self.memo.get(name) {
            return found.clone();
        }
        let bare = bare_name(name);
        if !self.loaded.contains_key(&bare) {
            self.read_tables_from_packs(std::slice::from_ref(&bare));
        }
        let files = self.loaded.get(&bare).cloned().unwrap_or_default();
        self.memo.insert(name.to_string(), files.clone());
        files
    }

    fn existing_values(&mut self, table: &str, column: &str) -> HashSet<String> {
        let key = format!("{table}|{column}");
        if let Some(found) = self.column_values.get(&key) {
            return found.clone();
        }
        let mut values = HashSet::new();
        for file in self.load_table(table) {
            for row in rows_of(self.call.scope, &file.table) {
                if let Some(value) = cell_value(&file.table, row, column) {
                    values.insert(value);
                }
            }
        }
        self.column_values.insert(key, values.clone());
        values
    }

    fn numeric_id(&mut self, table: &str, field: &str, field_type: &str) -> Option<String> {
        let key = format!("{table}|{field}");
        let existing = self.existing_values(table, field);
        let max = match field_type {
            "I32" | "F32" => 2147483647.0,
            "I64" | "F64" => 9007199254740991.0,
            _ => 32767.0,
        };
        for _ in 0..1000 {
            let candidate = Json::Num((self.ctx.determinism.rng.next_f64() * max).floor()).to_js_string();
            let generated = self.generated_ids.entry(key.clone()).or_default();
            if existing.contains(&candidate) || generated.contains(&candidate) {
                continue;
            }
            generated.insert(candidate.clone());
            return Some(candidate);
        }
        self.warnings.push(format!("Could not generate a unique numeric id for {table}.{field}"));
        None
    }

    /// `resolveChildRows`: (file, row index) of the rows a child hop reaches from one parent row.
    fn child_rows(&mut self, child: &TreeNode, parent: &LoadedFile, parent_row: usize) -> Vec<(Arc<LoadedFile>, usize)> {
        let files = self.load_table(&child.table);
        if files.is_empty() {
            self.warnings.push(format!("No rows found for table {}", child.table));
            return Vec::new();
        }
        let parent_rows = rows_of(self.call.scope, &parent.table);
        let row = &parent_rows[parent_row];
        let (match_column, match_value) = if child.forward {
            let reference_column = parent
                .table
                .table_schema
                .as_ref()
                .and_then(|schema| schema_fields(schema).into_iter().find(|field| field_name(field) == child.link_column).and_then(|field| field.get("is_reference").and_then(Json::as_arr).and_then(|reference| reference.get(1)).map(Json::to_js_string)))
                .unwrap_or_default();
            let column = if child.key_column.is_empty() { reference_column } else { child.key_column.clone() };
            (column, cell_value(&parent.table, row, &child.link_column))
        } else {
            let parent_column = files[0]
                .table
                .table_schema
                .as_ref()
                .and_then(|schema| schema_fields(schema).into_iter().find(|field| field_name(field) == child.link_column).and_then(|field| field.get("is_reference").and_then(Json::as_arr).and_then(|reference| reference.get(1)).map(Json::to_js_string)))
                .filter(|column| !column.is_empty());
            (child.link_column.clone(), parent_column.and_then(|column| cell_value(&parent.table, row, &column)))
        };
        let Some(value) = match_value.filter(|_| !match_column.is_empty()) else { return Vec::new() };
        let mut matches = Vec::new();
        for file in files {
            let rows = rows_of(self.call.scope, &file.table);
            for (index, candidate) in rows.iter().enumerate() {
                if cell_value(&file.table, candidate, &match_column).as_deref() == Some(value.as_str()) {
                    matches.push((Arc::clone(&file), index));
                }
            }
        }
        matches
    }

    /// `collectFileCopiesForCell`.
    fn collect_file_copies(&mut self, patterns: &[String], cell_value: &str, original_key: &str, new_key: &str, table: &str, field: &str) -> Option<String> {
        let art = self.art.as_ref()?;
        let mut queue: Vec<(String, String)> = Vec::new();
        let mut concrete = false;
        let mut wildcard: Option<String> = None;
        for pattern in patterns {
            if pattern.contains('*') {
                let swapped = if !original_key.is_empty() && cell_value.contains(original_key) { cell_value.split(original_key).collect::<Vec<_>>().join(new_key) } else { cell_value.to_string() };
                if swapped == cell_value {
                    continue;
                }
                let source_prefix = cut_at_star(&replace_first_percent(pattern, cell_value));
                let target_prefix = cut_at_star(&replace_first_percent(pattern, &swapped));
                for source in art.list(&source_prefix) {
                    let target = format!("{target_prefix}{}", utf16_tail(&source, utf16_len(&source_prefix)));
                    if target == source {
                        continue;
                    }
                    queue.push((source, target));
                    wildcard = Some(swapped.clone());
                }
                continue;
            }
            let source = pattern.split('%').collect::<Vec<_>>().join(cell_value);
            if !art.has(&source) {
                continue;
            }
            let target = pattern.split('%').collect::<Vec<_>>().join(new_key);
            if target == source {
                continue;
            }
            queue.push((source, target));
            concrete = true;
            let Some((mask_prefix, number, extension)) = mask_match(pattern) else { continue };
            let mut index = number.saturating_add(1);
            while index <= MAX_MASKS {
                let next = format!("{mask_prefix}{index}{extension}");
                let next_source = next.split('%').collect::<Vec<_>>().join(cell_value);
                if !art.has(&next_source) {
                    break;
                }
                let next_target = next.split('%').collect::<Vec<_>>().join(new_key);
                if next_target == next_source {
                    break;
                }
                queue.push((next_source, next_target));
                index += 1;
            }
        }
        for (source, target) in queue {
            if self.copy_targets.insert(target.clone()) {
                self.file_copies.push((source, target));
            }
        }
        if concrete {
            return Some(new_key.to_string());
        }
        if wildcard.is_some() {
            return wildcard;
        }
        let _ = (table, field);
        None
    }
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text.slice(units)`: everything after the first `units` UTF-16 code units.
fn utf16_tail(text: &str, units: usize) -> String {
    let all: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&all[units.min(all.len())..])
}

fn buffer_cell(field_type: &str, value: &str) -> Res<Json> {
    let bytes = type_to_buffer(field_type, &Json::Str(value.to_string()))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(obj([("type", Json::Str("Buffer".into())), ("val", obj([("$bytesHex", Json::Str(hex))]))]))
}

/// A cell as TypeScript's `structuredClone` of an amended cell, with `value` written into it.
fn set_cell(cell: &mut Json, field_type: &str, value: &str) -> Res<()> {
    let fields = buffer_cell(field_type, value)?;
    if let Json::Obj(object) = cell {
        object.insert("fields", Json::Arr(vec![fields]));
        object.insert("resolvedKeyValue", Json::Str(value.to_string()));
    }
    Ok(())
}

fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `resolveOverrideValue`.
fn resolve_override(value: &str, original: &str, field: &Json, warnings: &mut Vec<String>) -> String {
    let ty = field_type(field);
    let plain = !value.trim().is_empty() && !to_number(Some(&Json::Str(value.to_string()))).is_nan();
    if !is_numeric_type(&ty) || plain {
        return value.to_string();
    }
    if value.contains("{{") {
        warnings.push(format!("Override for {} still contains an unresolved flow option placeholder ('{value}'); check the option id", field_name(field)));
        return value.to_string();
    }
    let x = to_number(Some(&Json::Str(original.to_string())));
    let x = if x.is_nan() || x == 0.0 { 0.0 } else { x };
    match evaluate_formula(value, x) {
        Ok(result) => {
            if matches!(ty.as_str(), "I16" | "I32" | "I64") {
                Json::Num(js_round(result)).to_js_string()
            } else {
                Json::Num(result).to_js_string()
            }
        }
        Err(_) => {
            warnings.push(format!("Could not evaluate override formula '{value}' for {}; used it as written", field_name(field)));
            value.to_string()
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The passes


struct Pass<'p> {
    plan: &'p Plan,
    variant: &'p Variant,
    root_original: String,
    renames: HashMap<String, String>,
    renamed: Vec<(String, String, String)>,
    collected: Vec<Collected>,
    seen: HashSet<String>,
}

impl Engine<'_, '_> {
    fn walk(&mut self, pass: &mut Pass, node: &TreeNode, file: &Arc<LoadedFile>, row_index: usize) -> Res<()> {
        let Some(schema) = file.table.table_schema.clone() else { return Ok(()) };
        let rows = rows_of(self.call.scope, &file.table);
        let row = &rows[row_index];
        let identity = format!("{}|{}", node.table, row_identity(&file.table, row));
        if !pass.seen.insert(identity) {
            return Ok(());
        }
        if pass.collected.len() >= MAX_ROWS {
            return Err(format!("Deep clone exceeded {MAX_ROWS} rows. Narrow the clone plan or the input rows."));
        }
        if !node.key_column.is_empty() {
            if let Some(self_original) = cell_value(&file.table, row, &node.key_column) {
                let template = if node.name_template.is_empty() { pass.plan.name_template.as_str() } else { node.name_template.as_str() };
                let new_key = apply_prefix(apply_name_template(template, &pass.root_original, &self_original, &pass.variant.suffix), &pass.plan.prefix, pass.plan.use_prefix);
                pass.renames.insert(rename_key(&node.table, &node.key_column, &self_original), new_key.clone());
                pass.renamed.push((node.table.clone(), node.key_column.clone(), self_original));
                let existing = self.existing_values(&node.table, &node.key_column);
                if existing.contains(&new_key) {
                    let collision = format!("{}.{} already contains '{new_key}'", node.table, node.key_column);
                    if !self.collisions.contains(&collision) {
                        self.collisions.push(collision);
                    }
                }
            }
        }
        let _ = schema;
        pass.collected.push(Collected { table_name: node.table.clone(), file: Arc::clone(file), row: row_index });
        for child in &node.children {
            if !child.selected {
                continue;
            }
            for (child_file, child_row) in self.child_rows(child, file, row_index) {
                self.walk(pass, child, &child_file, child_row)?;
            }
        }
        Ok(())
    }

    fn follow_references(&mut self, pass: &mut Pass) -> Res<()> {
        let reverse = self.refs.get("reverseReferencesByTable").cloned().unwrap_or(Json::Null);
        let referenced = self.refs.get("referencedColumnsByTable").cloned().unwrap_or(Json::Null);
        let numeric = self.refs.get("numericIdFieldByTable").cloned().unwrap_or(Json::Null);
        for (table, column, original) in pass.renamed.clone() {
            let pairs: Vec<(String, String)> = reverse
                .get(&table)
                .and_then(|columns| columns.get(&column))
                .and_then(Json::as_arr)
                .map(|pairs| pairs.iter().filter_map(|pair| pair.as_arr().map(|pair| (text_of(pair.first()), text_of(pair.get(1))))).collect())
                .unwrap_or_default();
            for (ref_table, ref_column) in pairs {
                if TABLES_TO_IGNORE.contains(&ref_table.as_str()) {
                    continue;
                }
                for file in self.load_table(&ref_table) {
                    let Some(schema) = file.table.table_schema.clone() else { continue };
                    // The columns that give a row an identity: referenced ones, then the schema's keys.
                    let mut identity_columns: Vec<String> = referenced.get(&ref_table).and_then(Json::as_arr).map(|items| items.iter().map(Json::to_js_string).collect()).unwrap_or_default();
                    for field in schema_fields(&schema) {
                        if field.get("is_key").is_some_and(Json::is_truthy) && !identity_columns.contains(&field_name(field)) {
                            identity_columns.push(field_name(field));
                        }
                    }
                    let numeric_id = numeric.get(&ref_table).filter(|value| !matches!(value, Json::Null)).map(Json::to_js_string);
                    let part_of_identity = identity_columns.is_empty()
                        || identity_columns.contains(&ref_column)
                        || numeric_id.as_ref().is_some_and(|id| identity_columns.contains(id));
                    let rows = rows_of(self.call.scope, &file.table);
                    for (index, row) in rows.iter().enumerate() {
                        if cell_value(&file.table, row, &ref_column).as_deref() != Some(original.as_str()) {
                            continue;
                        }
                        if !part_of_identity {
                            let renamed = identity_columns.iter().any(|name| cell_value(&file.table, row, name).is_some_and(|value| pass.renames.contains_key(&rename_key(&ref_table, name, &value))));
                            if !renamed {
                                let warning = format!(
                                    "Skipped {ref_table} rows that reference {table}.{column} through {ref_column}: copying them would reuse their existing {} and override the original rows. Add {ref_table} to the clone plan if it should be cloned.",
                                    identity_columns.join("/")
                                );
                                if !self.warnings.contains(&warning) {
                                    self.warnings.push(warning);
                                }
                                continue;
                            }
                        }
                        let identity = format!("{ref_table}|{}", row_identity(&file.table, row));
                        if !pass.seen.insert(identity) {
                            continue;
                        }
                        if pass.collected.len() >= MAX_ROWS {
                            return Err(format!("Deep clone exceeded {MAX_ROWS} rows while following references. Turn off \"Also clone rows that reference the new keys\" or narrow the clone plan."));
                        }
                        pass.collected.push(Collected { table_name: ref_table.clone(), file: Arc::clone(&file), row: index });
                    }
                }
            }
        }
        Ok(())
    }

    /// The materialisation of one collected row.
    #[allow(clippy::needless_range_loop)]
    fn materialise(&mut self, plan: &Plan, pass: &Pass, entry: &Collected, all_overrides: &[Override]) -> Res<Vec<RowCell>> {
        let table = &entry.file.table;
        let schema = table.table_schema.clone().ok_or("no schema")?;
        let fields = schema_fields(&schema);
        let rows = rows_of(self.call.scope, table);
        let source = &rows[entry.row];
        let columns = table.columns();
        let mut cloned: Vec<Json> = source.iter().enumerate().map(|(index, cell)| table.cell_synth(&columns, index, cell).0).collect();
        let mut renamed_key: Option<(String, String)> = None;
        for index in 0..cloned.len() {
            let Some(field) = fields.get(index) else { continue };
            let current = cloned[index].get("resolvedKeyValue").map(Json::to_js_string).unwrap_or_else(|| "undefined".into());
            let name = text_of(cloned[index].get("name"));
            let mut new_value: Option<String> = None;
            if let Some(reference) = field.get("is_reference").and_then(Json::as_arr).filter(|reference| reference.len() > 1) {
                new_value = pass.renames.get(&rename_key(&text_of(reference.first()), &text_of(reference.get(1)), &current)).cloned();
            }
            if new_value.is_none() {
                if let Some(own) = pass.renames.get(&rename_key(&entry.table_name, &name, &current)) {
                    renamed_key = Some((current.clone(), own.clone()));
                    new_value = Some(own.clone());
                }
            }
            if let Some(value) = new_value {
                set_cell(&mut cloned[index], &field_type(field), &value)?;
            }
        }
        if let Some((original_key, new_key)) = renamed_key.clone() {
            for index in 0..cloned.len() {
                let Some(field) = fields.get(index) else { continue };
                let Some(source_cell) = source.get(index) else { continue };
                let patterns = parse_filename_paths(field);
                let source_value = cell_text(table, source_cell);
                if patterns.is_empty() || source_value.is_empty() {
                    continue;
                }
                if let Some(value) = self.collect_file_copies(&patterns, &source_value, &original_key, &new_key, &entry.table_name, &field_name(field)) {
                    set_cell(&mut cloned[index], &field_type(field), &value)?;
                }
            }
        }
        for item in all_overrides {
            if item.table.as_deref() != Some(entry.table_name.as_str()) {
                continue;
            }
            let Some(column) = item.column.as_deref() else {
                self.warnings.push(format!("Override target {}.undefined not found", entry.table_name));
                continue;
            };
            let Some(index) = fields.iter().position(|field| field_name(field) == column).filter(|index| *index < cloned.len()) else {
                self.warnings.push(format!("Override target {}.{column} not found", entry.table_name));
                continue;
            };
            let original = cell_value(table, source, column).unwrap_or_default();
            let template_value = apply_name_template(&item.value, &pass.root_original, &original, &pass.variant.suffix);
            let value = resolve_override(&template_value, &original, fields[index], &mut self.warnings);
            set_cell(&mut cloned[index], &field_type(fields[index]), &value)?;
        }
        let _ = plan;
        let numeric_field = self.refs.get("numericIdFieldByTable").and_then(|map| map.get(&entry.table_name)).filter(|value| !matches!(value, Json::Null)).map(Json::to_js_string).filter(|name| !name.is_empty());
        if let Some(numeric_field) = numeric_field {
            if let Some(index) = fields.iter().position(|field| field_name(field) == numeric_field).filter(|index| *index < cloned.len()) {
                if let Some(id) = self.numeric_id(&entry.table_name, &numeric_field, &field_type(fields[index])) {
                    set_cell(&mut cloned[index], &field_type(fields[index]), &id)?;
                }
            }
        }
        Ok(cloned.into_iter().map(|json| RowCell::Synth(SynthCell(json))).collect())
    }
}

/// The loc key of a row (`buildLocKey`).
fn loc_key(table_name: &str, loc_field: &str, row: &[RowCell], key_columns: &[usize]) -> String {
    let without = match table_name.rfind("_tables") {
        Some(at) => &table_name[..at],
        None => table_name,
    };
    let mut key = format!("{without}_{loc_field}_");
    for &column in key_columns {
        if let Some(RowCell::Synth(cell)) = row.get(column) {
            key.push_str(&cell.resolved_text());
        }
    }
    key
}

/// `getLocKeyColumns`.
fn loc_key_columns(schema: &SchemaVersion, referenced: &[String]) -> Vec<usize> {
    if let Some(order) = schema.json.get("localised_key_order").and_then(Json::as_arr).filter(|order| !order.is_empty()) {
        return order.iter().map(|item| to_number(Some(item)) as usize).collect();
    }
    let fields = schema_fields(schema);
    let key_column = if referenced.len() == 1 {
        Some(referenced[0].clone())
    } else {
        fields.iter().find(|field| field.get("is_key").is_some_and(Json::is_truthy)).map(|field| field_name(field))
    };
    let Some(key_column) = key_column.filter(|name| !name.is_empty()) else { return Vec::new() };
    fields.iter().position(|field| field_name(field) == key_column).into_iter().collect()
}

fn loc_schema() -> Option<Arc<SchemaVersion>> {
    let field = |name: &str, ty: &str, default: &str| {
        obj([
            ("name", Json::Str(name.into())),
            ("field_type", Json::Str(ty.into())),
            ("default_value", Json::Str(default.into())),
            ("is_key", Json::Bool(true)),
            ("is_filename", Json::Bool(false)),
            ("is_reference", Json::Arr(Vec::new())),
            ("description", Json::Str(String::new())),
            ("ca_order", Json::Num(0.0)),
            ("is_bitwise", Json::Num(0.0)),
            ("enum_values", Json::Obj(JsonObject::new())),
        ])
    };
    schema_with(Json::Num(1.0), vec![field("key", "StringU16", ""), field("text", "StringU16", ""), field("tooltip", "Boolean", "false")])
}

// ---------------------------------------------------------------------------------------------------------------
// Reading locs and art

/// The `(key, text)` pairs of every `.loc` file of a pack, later files and rows overriding (`getLocsTrie`). `None`:
/// the pack could not be read. A partial file is recorded when `record` is set.
fn read_locs(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>, path: &str, record: bool) -> Option<HashMap<String, String>> {
    let index = pack_index(ctx, path).ok()?;
    let mut map = HashMap::new();
    let mut partials: Vec<PartialSource> = Vec::new();
    for file in index.files.iter().filter(|file| file.name.ends_with(".loc")) {
        let bytes = index.payload_of(&file.name).ok()?;
        if record {
            let reason = if bytes.len() < 2 || bytes[0] != 0xff || bytes[1] != 0xfe {
                Some("Invalid LOC UTF-16 marker".to_string())
            } else if bytes.len() < 5 || bytes[2..5] != *b"LOC" {
                Some("Invalid LOC marker".to_string())
            } else {
                whmm_core::db::parse_loc_table_gui_partial(&bytes).ok().and_then(|partial| partial.error).map(|error| error.0)
            };
            if let Some(reason) = reason {
                partials.push(PartialSource { file: file.name.clone(), pack: Some(path.to_string()), reason, unverified: None });
            }
        }
        for (key, text) in whmm_core::db::parse_loc_rows(&bytes) {
            if !key.is_empty() {
                map.insert(String::from_utf16_lossy(&key), String::from_utf16_lossy(&text));
            }
        }
    }
    for source in partials {
        call.scope.record_partial_file(source);
    }
    Some(map)
}

// ---------------------------------------------------------------------------------------------------------------
// The node

fn failure(message: impl Into<String>) -> Res<NodeResult<FlowData>> {
    Ok(NodeResult::failure(message))
}

/// `executeDeepCloneNode`.
pub fn deep_clone(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Res<NodeResult<FlowData>> {
    let Some(FlowData::Tables(input)) = call.input.one().cloned() else { return failure("Invalid input: Expected TableSelection data") };
    let parsed = get_node_config(call.config, call.text_value).filter(Json::is_truthy);
    let Some(parsed) = parsed.map(Some) else { return failure("Invalid node configuration") };
    let Some(tree_json) = config_field(&parsed, "cloneTree").filter(|tree| tree.get("table").is_some_and(Json::is_truthy)) else {
        return failure("No clone plan configured: pick which referenced tables to clone");
    };
    let selection = |tables: Vec<Arc<TableEntry>>| NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: input.source_files.clone() }))));
    if input.tables.is_empty() {
        return Ok(selection(Vec::new()));
    }

    let search_packs = source_files_with_base(ctx, &input, true);
    let root_name = bare_name(&text_of(tree_json.get("table")));
    let root_files: Vec<Arc<LoadedFile>> = input
        .tables
        .iter()
        .filter(|entry| entry.table.has_schema_rows())
        .map(|entry| Arc::new(LoadedFile { table: Arc::clone(&entry.table) }))
        .collect();

    let mut tree = TreeNode::parse(tree_json);
    tree.table = root_name.clone();
    let template = truthy_text(config_field(&parsed, "nameTemplate"));
    let plan = Plan {
        tree,
        name_template: if template.is_empty() { "{original}{variant}".into() } else { template },
        use_prefix: !matches!(config_field(&parsed, "useModdersPrefix"), Some(Json::Bool(false))),
        prefix: {
            let own = truthy_text(config_field(&parsed, "moddersPrefix"));
            if own.is_empty() { ctx.env.app_data.modders_prefix.clone() } else { own }
        },
        axes: config_field(&parsed, "variantAxes").and_then(Json::as_arr).cloned().unwrap_or_default(),
        overrides: config_field(&parsed, "columnOverrides").and_then(Json::as_arr).map(|items| items.iter().map(Override::parse).collect()).unwrap_or_default(),
        generate_loc: !matches!(config_field(&parsed, "generateLoc"), Some(Json::Bool(false))),
        auto_follow: !matches!(config_field(&parsed, "autoFollowReferences"), Some(Json::Bool(false))),
    };
    let refs = ctx.env.deep_clone_references.clone();
    let reverse = refs.get("reverseReferencesByTable").cloned().unwrap_or(Json::Null);

    let data_folder = ctx.env.data_folder.clone();
    let game = ctx.env.app_data.current_game.clone();
    let locale_path = (!data_folder.is_empty()).then(|| join(&data_folder, "local_en.pack"));

    let mut engine = Engine {
        ctx,
        call,
        search_packs,
        loaded: HashMap::new(),
        memo: HashMap::new(),
        column_values: HashMap::new(),
        generated_ids: HashMap::new(),
        warnings: Vec::new(),
        collisions: Vec::new(),
        refs,
        art: None,
        file_copies: Vec::new(),
        copy_targets: HashSet::new(),
        loc_lookups: Vec::new(),
    };

    // Locs: the vanilla locale pack first, then every loaded search pack.
    if plan.generate_loc {
        let mut paths: Vec<(String, bool)> = Vec::new();
        if let Some(locale) = locale_path.as_ref().filter(|path| std::path::Path::new(path).exists()) {
            if let Some(map) = read_locs(engine.ctx, engine.call, locale, false) {
                if !map.is_empty() {
                    engine.loc_lookups.push(map);
                }
            }
            if engine.loc_lookups.is_empty() {
                paths.push((locale.clone(), true));
            }
        }
        for pack in &engine.search_packs {
            if !pack.get("loaded").is_some_and(Json::is_truthy) {
                continue;
            }
            let Some(path) = pack.get("path").and_then(Json::as_str) else { continue };
            if !engine.loc_lookups.is_empty() && Some(path) == locale_path.as_deref() {
                continue;
            }
            paths.push((path.to_string(), true));
        }
        let mut seen: HashSet<String> = HashSet::new();
        for (path, record) in paths {
            if !seen.insert(path.clone()) {
                continue;
            }
            if let Some(map) = read_locs(engine.ctx, engine.call, &path, record) {
                engine.loc_lookups.push(map);
            }
        }
    }

    let planned = collect_planned(&plan.tree, if plan.auto_follow { &reverse } else { &Json::Null }, &|name: &str| TABLES_TO_IGNORE.contains(&name));
    engine.read_tables_from_packs(&planned);

    // Folders named by `filename_relative_path` on the planned tables.
    let mut folders: Vec<String> = Vec::new();
    for table in &planned {
        let first = engine.ctx.env.schemas.get(table).and_then(Json::as_arr).and_then(|versions| versions.first()).cloned();
        for field in first.as_ref().and_then(|version| version.get("fields")).and_then(Json::as_arr).into_iter().flatten() {
            for pattern in parse_filename_paths(field) {
                let fixed = pattern.split(['%', '*']).next().unwrap_or("");
                if let Some(at) = fixed.rfind('\\') {
                    let folder = fixed[..=at].to_string();
                    if !folders.contains(&folder) {
                        folders.push(folder);
                    }
                }
            }
        }
    }
    if !folders.is_empty() {
        let mut art = Art { names: Vec::new(), index: HashMap::new() };
        let add = |art: &mut Art, name: String, pack: String| {
            if !art.index.contains_key(&name) {
                art.index.insert(name.clone(), art.names.len());
                art.names.push((name, pack));
            }
        };
        let mut seen: HashSet<String> = HashSet::new();
        for pack in engine.search_packs.clone() {
            if !pack.get("loaded").is_some_and(Json::is_truthy) {
                continue;
            }
            let Some(path) = pack.get("path").and_then(Json::as_str) else { continue };
            if !seen.insert(path.to_string()) {
                continue;
            }
            let Ok(index) = pack_index(engine.ctx, path) else { continue };
            for file in &index.files {
                if folders.iter().any(|folder| file.name.starts_with(folder.as_str())) {
                    add(&mut art, file.name.clone(), path.to_string());
                }
            }
        }
        if !data_folder.is_empty() {
            for folder in &folders {
                for (name, pack) in vanilla_files_under_prefix(engine.ctx, folder) {
                    add(&mut art, name, join(&data_folder, &pack));
                }
            }
        }
        if !art.names.is_empty() {
            engine.art = Some(art);
        }
    }

    let outcome = run_plan(&mut engine, &root_files, &plan);
    let result = match outcome {
        Ok(result) => result,
        Err(message) => return failure(format!("Deep clone failed: {message}")),
    };
    let _ = game;

    // The tables: `{...firstInput, name, file_size: 0, start_pos: 0, tableSchema, schemaFields, version, entryCount}`.
    let source_table = root_files.first().map(|file| Arc::clone(&file.table));
    let first = &input.tables[0];
    let mut tables: Vec<Arc<TableEntry>> = Vec::new();
    let mut push_table = |name: String, schema: Arc<SchemaVersion>, version: Option<i32>, rows: Vec<Vec<RowCell>>, prefix: Option<String>, suffix: Option<String>| {
        let base = source_table.as_ref().map(|table| table.with_rows(None));
        let count = rows.len();
        let mut built = base.unwrap_or_else(|| PackedTable::hand_built(String::new(), None, Vec::new()).with_rows(None));
        built.name = format!("db\\{name}\\deepclone");
        built.file_size = 0;
        built.start_pos = 0;
        built.table_schema = Some(schema);
        built.rows = Some(rows);
        built.tail = Vec::new();
        built.version = version;
        built.entry_count = Some(count);
        built.payload = None;
        built.raw = None;
        tables.push(Arc::new(TableEntry {
            file_name: format!("db\\{name}\\deepclone"),
            name,
            source_name: first.source_name.clone(),
            source_path: first.source_path.clone(),
            table: Arc::new(built),
            adjusted: None,
            output: (prefix.is_some() || suffix.is_some()).then(|| EntryOutput { output_path_prefix: prefix, output_path_suffix: suffix, ..EntryOutput::default() }),
        }));
    };
    for table in result.tables {
        push_table(table.table_name, table.schema, table.version, table.rows, None, None);
    }
    if let Some((rows, schema)) = result.loc {
        push_table("deepclone_loc".to_string(), schema, Some(1), rows, Some("text\\db\\".to_string()), Some(".loc".to_string()));
    }

    tables.extend(file_copy_entries(engine.ctx, engine.art.as_ref(), &result.file_copies, &first.source_name, &first.source_path));

    Ok(selection(tables))
}

/// The bytes of every key-addressed file as raw entries, grouped by the pack that holds it (`buildFileCopyOutputs`).
/// A file no pack holds, a pack that does not open and a file that does not read are left out.
fn file_copy_entries(ctx: &mut FlowContext, art: Option<&Art>, file_copies: &[(String, String)], source_name: &str, source_path: &str) -> Vec<Arc<TableEntry>> {
    let mut tables: Vec<Arc<TableEntry>> = Vec::new();
    let mut by_pack: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for (source, target) in file_copies {
        let Some(pack_path) = art.and_then(|art| art.index.get(source).map(|at| art.names[*at].1.clone())) else { continue };
        match by_pack.iter_mut().find(|(path, _)| *path == pack_path) {
            Some(slot) => slot.1.push((source.clone(), target.clone())),
            None => by_pack.push((pack_path, vec![(source.clone(), target.clone())])),
        }
    }
    for (pack_path, copies) in by_pack {
        let Ok(index) = pack_index(ctx, &pack_path) else { continue };
        let mut bytes: HashMap<&str, Arc<Vec<u8>>> = HashMap::new();
        let mut unreadable = false;
        for (source, _) in &copies {
            if bytes.contains_key(source.as_str()) {
                continue;
            }
            let present = index.files.binary_search_by(|file| whmm_core::js::cmp_utf16(&file.name, source)).is_ok();
            if !present {
                continue;
            }
            match index.payload_of(source) {
                Ok(content) => {
                    bytes.insert(source, Arc::new(content));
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
        for (source, target) in &copies {
            let Some(content) = bytes.get(source.as_str()) else { continue };
            let entry = crate::nodes::packops::raw_entry(target, source_name, source_path, Arc::clone(content), None);
            tables.push(entry);
        }
    }
    tables
}

struct PlanResult {
    tables: Vec<OutputTable>,
    loc: Option<(Vec<Vec<RowCell>>, Arc<SchemaVersion>)>,
    file_copies: Vec<(String, String)>,
}

/// `executeDeepClonePlan`.
fn run_plan(engine: &mut Engine, root_files: &[Arc<LoadedFile>], plan: &Plan) -> Res<PlanResult> {
    let variants = expand_variants(&plan.axes);
    if variants.len() > MAX_VARIANTS {
        return Err(format!("Deep clone would produce {} variants, above the limit of {MAX_VARIANTS}. Reduce the number of variant axes or values.", variants.len()));
    }
    if plan.tree.table.is_empty() {
        return Err("No clone plan configured".into());
    }
    if plan.use_prefix && plan.prefix.trim().is_empty() {
        return Err("The deep clone node is set to prepend the modders prefix, but no prefix is saved with the flow. Set a modders prefix in the app options and reopen the flow, or untick \"Prepend modders prefix\".".into());
    }
    if variants.len() > 1 {
        for table in templates_missing_variant(&plan.tree, &plan.name_template) {
            engine.warnings.push(format!("{table} has a key template without {{variant}}, so all {} variants would share one key. Add {{variant}} to the template.", variants.len()));
        }
    }

    let mut output: Vec<OutputTable> = Vec::new();
    let mut emitted: HashSet<String> = HashSet::new();
    // Cloned rows with their source, per table in output order, for the loc keys.
    let mut pairs: Vec<(String, ClonedRows)> = Vec::new();
    let mut cloned_count = 0usize;

    for root_file in root_files {
        if root_file.table.table_schema.is_none() {
            engine.warnings.push(format!("Input table {} has no schema and was skipped", bare_name(&plan.tree.table)));
            continue;
        }
        let root_rows = rows_of(engine.call.scope, &root_file.table).len();
        for row_index in 0..root_rows {
            for variant in &variants {
                let root_row = &rows_of(engine.call.scope, &root_file.table)[row_index];
                let root_original = if plan.tree.key_column.is_empty() { String::new() } else { cell_value(&root_file.table, root_row, &plan.tree.key_column).unwrap_or_default() };
                let mut pass = Pass { plan, variant, root_original, renames: HashMap::new(), renamed: Vec::new(), collected: Vec::new(), seen: HashSet::new() };
                engine.walk(&mut pass, &plan.tree, root_file, row_index)?;
                if plan.auto_follow {
                    engine.follow_references(&mut pass)?;
                }
                let mut all_overrides = plan.overrides.clone();
                all_overrides.extend(variant.overrides.iter().cloned());
                for entry in &pass.collected {
                    let cloned = engine.materialise(plan, &pass, entry, &all_overrides)?;
                    let key = format!("{}|{}", entry.table_name, cloned.iter().map(|cell| if let RowCell::Synth(cell) = cell { cell.resolved_text() } else { String::new() }).collect::<String>());
                    if !emitted.insert(key) {
                        continue;
                    }
                    let schema = entry.file.table.table_schema.clone().ok_or("no schema")?;
                    let slot = match output.iter().position(|table| table.table_name == entry.table_name) {
                        Some(slot) => slot,
                        None => {
                            output.push(OutputTable { table_name: entry.table_name.clone(), schema, version: entry.file.table.version, rows: Vec::new() });
                            pairs.push((entry.table_name.clone(), Vec::new()));
                            output.len() - 1
                        }
                    };
                    output[slot].rows.push(cloned.clone());
                    cloned_count += 1;
                    pairs[slot].1.push((cloned, Arc::clone(&entry.file), entry.row));
                }
            }
        }
    }
    let _ = cloned_count;

    let mut loc = None;
    if plan.generate_loc {
        let mut loc_rows: Vec<Vec<RowCell>> = Vec::new();
        let mut seen_keys: HashSet<String> = HashSet::new();
        for (slot, (table_name, rows)) in pairs.iter().enumerate() {
            let schema = &output[slot].schema;
            let localised = schema.json.get("localised_fields").and_then(Json::as_arr).cloned().unwrap_or_default();
            if localised.is_empty() {
                continue;
            }
            let referenced: Vec<String> = engine.refs.get("referencedColumnsByTable").and_then(|map| map.get(table_name)).and_then(Json::as_arr).map(|items| items.iter().map(Json::to_js_string).collect()).unwrap_or_default();
            let key_columns = loc_key_columns(schema, &referenced);
            if key_columns.is_empty() {
                continue;
            }
            for loc_field in &localised {
                let loc_name = field_name(loc_field);
                for (cloned, file, source_row) in rows {
                    let new_key = loc_key(table_name, &loc_name, cloned, &key_columns);
                    if !seen_keys.insert(new_key.clone()) {
                        continue;
                    }
                    let source_cells: Vec<RowCell> = {
                        let table = &file.table;
                        let columns = table.columns();
                        rows_of(engine.call.scope, table)[*source_row].iter().enumerate().map(|(index, cell)| RowCell::Synth(table.cell_synth(&columns, index, cell))).collect()
                    };
                    let original_key = loc_key(table_name, &loc_name, &source_cells, &key_columns);
                    let text = engine.loc_lookups.iter().find_map(|lookup| lookup.get(&original_key).filter(|value| !value.is_empty()).cloned()).unwrap_or_default();
                    let values = [(&new_key, "StringU16", "key", true), (&text, "StringU16", "text", true), (&"0".to_string(), "Boolean", "tooltip", true)];
                    let mut row = Vec::new();
                    for (value, ty, name, is_key) in values {
                        row.push(RowCell::Synth(SynthCell(obj([
                            ("name", Json::Str(name.to_string())),
                            ("resolvedKeyValue", Json::Str(value.clone())),
                            ("type", Json::Str("Buffer".into())),
                            ("fields", Json::Arr(vec![buffer_cell(ty, value)?])),
                            ("isKey", Json::Bool(is_key)),
                        ]))));
                    }
                    loc_rows.push(row);
                }
            }
        }
        if !loc_rows.is_empty() {
            loc = loc_schema().map(|schema| (loc_rows, schema));
        }
    }
    let _ = schema_of;
    Ok(PlanResult { tables: output, loc, file_copies: std::mem::take(&mut engine.file_copies) })
}

#[cfg(test)]
#[path = "deepclone_tests.rs"]
mod ported_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> Json {
        Json::parse(text).unwrap()
    }

    #[test]
    fn templates_expand_replacement_patterns_and_an_empty_one_means_the_default() {
        assert_eq!(apply_name_template("{original}_{selfOriginal}{variant}", "a$&", "b", "_v"), "a{original}_b_v");
        assert_eq!(apply_name_template("", "root", "self", "_x"), "root_x");
        assert_eq!(apply_name_template("a{variant}", "o", "s", "$$"), "a$");
        assert_eq!(apply_prefix("pj_x".into(), "pj_", true), "pj_x");
        assert_eq!(apply_prefix("x".into(), "pj_", true), "pj_x");
        assert_eq!(apply_prefix("x".into(), "pj_", false), "x");
    }

    #[test]
    fn range_axes_count_like_the_editor() {
        let values = |axis: &str| expand_range_axis(&json(axis)).into_iter().map(|(suffix, _)| suffix).collect::<Vec<_>>();
        assert_eq!(values(r#"{"rangeEnd":"3"}"#), ["_1", "_2", "_3"]);
        assert_eq!(values(r#"{"rangeStart":"5","rangeEnd":"1","rangeStep":"-2","rangeSuffix":"v{n}"}"#), ["v5", "v3", "v1"]);
        assert!(values(r#"{"rangeStart":"3","rangeEnd":"1"}"#).is_empty());
        assert!(values(r#"{"rangeEnd":"x"}"#).is_empty());
        assert!(values(r#"{"rangeEnd":"3","rangeStep":"0"}"#).is_empty());
        assert_eq!(values(r#"{"rangeEnd":"5000"}"#).len(), MAX_RANGE_VALUES + 1);
        assert_eq!(values(r#"{"rangeStart":0.5,"rangeEnd":1.6}"#), ["_0.5", "_1.5"]);
    }

    #[test]
    fn wildcard_and_mask_patterns() {
        assert_eq!(cut_at_star(&replace_first_percent("a\\%\\*", "k")), "a\\k\\");
        assert_eq!(replace_first_percent("%_%", "k$$"), "k$_%");
        assert_eq!(mask_match("ui\\%_mask2.png"), Some(("ui\\%_mask".to_string(), 2, ".png".to_string())));
        assert_eq!(mask_match("ui\\%_mask_x_mask12.png"), Some(("ui\\%_mask_x_mask".to_string(), 12, ".png".to_string())));
        assert_eq!(mask_match("ui\\%.png"), None);
        assert_eq!(mask_match("ui\\%_mask2"), None);
    }

    #[test]
    fn planned_tables_follow_selected_hops_and_skip_the_ignored() {
        let tree = TreeNode::parse(&json(
            r#"{"table":"db\\a_tables\\x","keyColumn":"k","direction":"forward","selected":true,"children":[
                {"table":"b_tables","keyColumn":"","selected":true,"children":[]},
                {"table":"c_tables","keyColumn":"k","selected":false,"children":[]}]}"#,
        ));
        let reverse = json(r#"{"a_tables":{"k":[["r_tables","c"],["main_unit_ownership_content_pack_junctions_tables","c"]]}}"#);
        let ignored = |name: &str| TABLES_TO_IGNORE.contains(&name);
        assert_eq!(collect_planned(&tree, &reverse, &ignored), ["a_tables", "r_tables", "b_tables"]);
        assert_eq!(collect_planned(&tree, &Json::Null, &ignored), ["a_tables", "b_tables"]);
        assert_eq!(templates_missing_variant(&tree, "x"), ["db\\a_tables\\x"]);
    }
}
