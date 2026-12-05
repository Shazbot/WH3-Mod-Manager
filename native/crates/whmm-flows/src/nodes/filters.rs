//! Row filters and the duplicate remover: `filter`, `multifilter` and `deduplicate` (`nodeExecutor.ts`).
//! Hazards kept: conditions fold left with the PRECEDING active condition's operator (no AND precedence); a condition
//! on a column the table lacks is dropped, not forced to true; `flowOptionResolvedEmpty` is a non-match; an invalid
//! regex never matches; candidates split on `\r?\n`; the match modes lowercase with `toLowerCase`; `multifilter`
//! writes outputs by split id (a repeated id overwrites its earlier entry, a repeated value shares rows); `deduplicate`
//! compares 53-bit `cyrb53` hashes, not strings, across ALL input tables (a collision is a duplicate), and its
//! `dedupeAgainstVanilla` reads the base DB pack's matching tables.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use regress::{Flags, Regex};
use whmm_core::js::lower;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::{Json, JsonObject};
use crate::model::NodeResult;
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::paths::join;
use crate::prepare::split_multiline_option_value;
use crate::tables::{get_table_files_for_pack_and_tables, PackedTable, RowCell, TableEntry};
use crate::taint::{data_whole, select_entries, DataTaint, ResultTaint};

fn table_input(call: &NodeCall<'_, FlowData>) -> Option<Arc<TableSelectionData>> {
    match call.input.one() {
        Some(FlowData::Tables(data)) => Some(Arc::clone(data)),
        _ => None,
    }
}

/// `x.trim()` on a JS value: the V8 TypeError text when it is not a string.
fn js_trim_of(value: Option<&Json>) -> Result<String, String> {
    match value {
        Some(Json::Str(text)) => Ok(js_trim(text).to_string()),
        None => Err("Cannot read properties of undefined (reading 'trim')".into()),
        Some(Json::Null) => Err("Cannot read properties of null (reading 'trim')".into()),
        Some(_) => Err("filter.value.trim is not a function".into()),
    }
}

#[derive(Debug)]
struct Condition {
    column: String,
    value: String,
    not: bool,
    and: bool,
    mode: &'static str,
    resolved_empty: bool,
}

/// Reads the `filters` rows. A row is active when `column && (value.trim() || flowOptionResolvedEmpty)`.
fn active_conditions(filters: &[Json]) -> Result<(bool, Vec<Condition>), String> {
    let mut any_active = false;
    let mut conditions = Vec::new();
    for filter in filters {
        let column = filter.get("column").filter(|value| value.is_truthy()).map(Json::to_js_string);
        let resolved_empty = filter.get("flowOptionResolvedEmpty").is_some_and(Json::is_truthy);
        let Some(column) = column else { continue };
        let value = js_trim_of(filter.get("value"))?;
        if value.is_empty() && !resolved_empty {
            continue;
        }
        any_active = true;
        conditions.push(Condition {
            column,
            value: filter.get("value").map(Json::to_js_string).unwrap_or_default(),
            not: filter.get("not").is_some_and(Json::is_truthy),
            and: filter.get("operator").and_then(Json::as_str) == Some("AND"),
            mode: match filter.get("matchMode").and_then(Json::as_str) {
                Some("partial") => "partial",
                Some("regex") => "regex",
                _ => "full",
            },
            resolved_empty,
        });
    }
    Ok((any_active, conditions))
}

fn candidates(value: &str) -> Vec<String> {
    if value.contains('\n') || value.contains('\r') {
        split_multiline_option_value(value).into_iter().map(|candidate| candidate.to_js_string()).collect()
    } else {
        vec![value.to_string()]
    }
}

#[derive(Default)]
struct RegexCache(HashMap<String, Option<Regex>>);

impl RegexCache {
    fn is_match(&mut self, candidate: &str, text: &str) -> bool {
        let regex = self.0.entry(candidate.to_string()).or_insert_with(|| {
            let units: Vec<u32> = candidate.encode_utf16().map(u32::from).collect();
            Regex::from_unicode(units.into_iter(), Flags { icase: true, ..Flags::default() }).ok()
        });
        let units: Vec<u16> = text.encode_utf16().collect();
        regex.as_ref().is_some_and(|regex| regex.find_from_ucs2(&units, 0).next().is_some())
    }
}

/// `matchesFilterValue`.
fn matches_value(cell: &str, value: &str, mode: &str, cache: &mut RegexCache) -> bool {
    let candidates = candidates(value);
    if mode == "regex" {
        return candidates.iter().any(|candidate| cache.is_match(candidate, cell));
    }
    let lowered = lower(cell);
    candidates.iter().any(|candidate| if mode == "partial" { lowered.contains(&lower(candidate)) } else { lower(candidate) == lowered })
}

fn cell_named<'a>(table: &'a PackedTable, row: &'a [RowCell], column: &str) -> Option<&'a RowCell> {
    table.find_cell(row, column)
}

/// `matchesRow`.
fn matches_row(table: &PackedTable, row: &[RowCell], conditions: &[Condition], cache: &mut RegexCache) -> bool {
    let mut results: Vec<(bool, bool)> = Vec::new();
    for condition in conditions {
        let Some(cell) = cell_named(table, row, &condition.column) else { continue };
        let value = table.resolved(cell);
        let mut matches = if condition.resolved_empty { false } else { matches_value(&value, &condition.value, condition.mode, cache) };
        if condition.not {
            matches = !matches;
        }
        results.push((matches, condition.and));
    }
    if results.is_empty() {
        return true;
    }
    let mut result = results[0].0;
    for index in 1..results.len() {
        // The operator of the preceding *active* condition.
        result = if results[index - 1].1 { result && results[index].0 } else { result || results[index].0 };
    }
    result
}

fn with_rows(entry: &Arc<TableEntry>, rows: Vec<Vec<RowCell>>) -> Arc<TableEntry> {
    Arc::new(TableEntry {
        name: entry.name.clone(),
        file_name: entry.file_name.clone(),
        source_name: entry.source_name.clone(),
        source_path: entry.source_path.clone(),
        table: Arc::new(entry.table.with_rows(Some(rows))),
        adjusted: None,
        output: None,
    })
}

fn tables_payload(tables: Vec<Arc<TableEntry>>, input: &TableSelectionData) -> FlowData {
    FlowData::Tables(Arc::new(TableSelectionData { tables, source_files: input.source_files.clone() }))
}

/// `executeFilterNode`.
pub fn filter(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(input) = table_input(call) else { return NodeResult::failure("Invalid input: Expected TableSelection data") };
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid filter configuration");
    }
    let filters: Vec<Json> = match config_field(&parsed, "filters") {
        Some(Json::Arr(items)) => items.clone(),
        _ => Vec::new(),
    };
    let (any_active, conditions) = match active_conditions(&filters) {
        Ok(found) => found,
        Err(message) => return NodeResult::failure(message),
    };
    let passthrough_taint = call.scope.current_single_input().cloned().unwrap_or_else(DataTaint::clean);
    if filters.is_empty() || !any_active {
        call.scope.set_narrowed_output(ResultTaint::data(passthrough_taint), false);
        return NodeResult::ok(Some(FlowData::Tables(input)));
    }
    let mut cache = RegexCache::default();
    let mut matched: Vec<Arc<TableEntry>> = Vec::new();
    let mut match_sources: Vec<Vec<usize>> = Vec::new();
    let mut others: Vec<Arc<TableEntry>> = Vec::new();
    let mut other_sources: Vec<Vec<usize>> = Vec::new();
    for (index, entry) in input.tables.iter().enumerate() {
        if !entry.table.has_schema_rows() {
            matched.push(Arc::clone(entry));
            match_sources.push(vec![index]);
            continue;
        }
        let rows = rows_of(call.scope, &entry.table).to_vec();
        let (pass, fail): (Vec<Vec<RowCell>>, Vec<Vec<RowCell>>) =
            rows.into_iter().partition(|row| matches_row(&entry.table, row, &conditions, &mut cache));
        matched.push(with_rows(entry, pass));
        match_sources.push(vec![index]);
        if !fail.is_empty() {
            others.push(with_rows(entry, fail));
            other_sources.push(vec![index]);
        }
    }
    let count = input.tables.len();
    call.scope.set_narrowed_output(
        ResultTaint {
            data: select_entries(Some(&passthrough_taint), count, &match_sources, true),
            by_handle: None,
            else_data: Some(select_entries(Some(&passthrough_taint), count, &other_sources, true)),
        },
        false,
    );
    let mut result = NodeResult::ok(Some(tables_payload(matched, &input)));
    result.else_data = Some(tables_payload(others, &input));
    result
}

/// `Object.entries` order of an object built by assigning `key` repeatedly: array-index keys ascending first, the rest
/// in first-assignment order; a repeated key keeps its first position.
fn js_key_order(keys: &[String]) -> Vec<String> {
    let mut order = JsonObject::new();
    for key in keys {
        order.insert(key.clone(), Json::Null);
    }
    order.keys().cloned().collect()
}

/// The tables of one multifilter output and the input entry each came from.
type SplitOutput = (Vec<Arc<TableEntry>>, Vec<Vec<usize>>);

/// `executeMultiFilterNode`.
pub fn multi_filter(call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(input) = table_input(call) else { return NodeResult::failure("Invalid input: Expected TableSelection data") };
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid multi-filter configuration");
    }
    let selected = match config_field(&parsed, "selectedColumn") {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    };
    let empty = || NodeResult::ok(Some(FlowData::Json(Json::Obj(JsonObject::new()))));
    if selected.is_empty() {
        return empty();
    }
    struct Split {
        id: String,
        value: String,
    }
    let mut splits: Vec<Split> = Vec::new();
    if let Some(Json::Arr(items)) = config_field(&parsed, "splitValues") {
        for item in items {
            if !item.get("enabled").is_some_and(Json::is_truthy) {
                continue;
            }
            match js_trim_of(item.get("value")) {
                Ok(trimmed) if !trimmed.is_empty() => splits.push(Split {
                    id: item.get("id").map(Json::to_js_string).unwrap_or_else(|| "undefined".into()),
                    value: item.get("value").map(Json::to_js_string).unwrap_or_default(),
                }),
                Ok(_) => {}
                Err(message) => return NodeResult::failure(message.replace("filter.value", "s.value")),
            }
        }
    }
    if splits.is_empty() {
        return empty();
    }
    // Output tables per id: a repeated id resets its earlier entry first, as `multiOutputs[id] = {...}` does.
    let mut outputs: HashMap<String, SplitOutput> = HashMap::new();
    for split in &splits {
        outputs.insert(split.id.clone(), (Vec::new(), Vec::new()));
    }
    for (index, entry) in input.tables.iter().enumerate() {
        if !entry.table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, &entry.table).to_vec();
        let mut by_value: HashMap<&str, Vec<Vec<RowCell>>> = HashMap::new();
        for row in rows {
            let Some(cell) = cell_named(&entry.table, &row, &selected) else { continue };
            let text = entry.table.resolved(cell);
            if let Some(split) = splits.iter().find(|split| text == split.value) {
                by_value.entry(split.value.as_str()).or_default().push(row);
            }
        }
        for split in &splits {
            let matching = by_value.get(split.value.as_str()).cloned().unwrap_or_default();
            if !matching.is_empty() {
                let output = outputs.get_mut(&split.id).expect("every id has an output");
                output.0.push(with_rows(entry, matching));
                output.1.push(vec![index]);
            }
        }
    }
    let ids: Vec<String> = splits.iter().map(|split| split.id.clone()).collect();
    let order = js_key_order(&ids);
    let multi_input = call.scope.current_single_input().cloned();
    let count = input.tables.len();
    let mut entries = Vec::new();
    let mut by_handle = Vec::new();
    for id in order {
        let (tables, sources) = outputs.remove(&id).unwrap_or_default();
        by_handle.push((id.clone(), select_entries(multi_input.as_ref(), count, &sources, true)));
        entries.push((id, tables_payload(tables, &input)));
    }
    call.scope.set_narrowed_output(
        ResultTaint { data: DataTaint::base(data_whole(multi_input.as_ref())), by_handle: Some(by_handle), else_data: None },
        false,
    );
    NodeResult::ok(Some(FlowData::Multi(Arc::new(entries))))
}

/// `cyrb53(str)`: the 53-bit hash over UTF-16 code units.
pub fn cyrb53(text: &str) -> f64 {
    let (mut h1, mut h2): (i32, i32) = (0xdeadbeef_u32 as i32, 0x41c6ce57_u32 as i32);
    for unit in text.encode_utf16() {
        let ch = i32::from(unit);
        h1 = (h1 ^ ch).wrapping_mul(2_654_435_761_u32 as i32);
        h2 = (h2 ^ ch).wrapping_mul(1_597_334_677_u32 as i32);
    }
    h1 = (h1 ^ (((h1 as u32) >> 16) as i32)).wrapping_mul(2_246_822_507_u32 as i32);
    h1 ^= (h2 ^ (((h2 as u32) >> 13) as i32)).wrapping_mul(3_266_489_909_u32 as i32);
    h2 = (h2 ^ (((h2 as u32) >> 16) as i32)).wrapping_mul(2_246_822_507_u32 as i32);
    h2 ^= (h1 ^ (((h1 as u32) >> 13) as i32)).wrapping_mul(3_266_489_909_u32 as i32);
    4_294_967_296.0 * f64::from(2_097_151 & h2) + f64::from(h1 as u32)
}

fn row_hash(table: &PackedTable, row: &[RowCell], columns: &[String]) -> u64 {
    let mut concat = String::new();
    for column in columns {
        if let Some(cell) = cell_named(table, row, column) {
            concat.push_str(&table.resolved(cell));
        }
    }
    cyrb53(&concat) as u64
}

/// `executeDeduplicateNode`.
pub fn deduplicate(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> NodeResult<FlowData> {
    let Some(input) = table_input(call) else { return NodeResult::failure("Invalid input: Expected TableSelection data") };
    let parsed = get_node_config(call.config, call.text_value);
    if !parsed.as_ref().is_some_and(Json::is_truthy) {
        return NodeResult::failure("Invalid deduplicate configuration");
    }
    let columns: Vec<String> = match config_field(&parsed, "dedupeByColumns") {
        Some(Json::Arr(items)) => items.iter().map(Json::to_js_string).collect(),
        _ => Vec::new(),
    };
    let against_vanilla = config_field(&parsed, "dedupeAgainstVanilla").is_some_and(Json::is_truthy);
    if columns.is_empty() {
        return NodeResult::failure("No dedupe by columns specified");
    }
    let mut vanilla_hashes: HashSet<u64> = HashSet::new();
    if against_vanilla {
        if let Some(name) = crate::nodes::sources::base_pack_name(&ctx.env.app_data.current_game) {
            let folder = ctx.env.data_folder.clone();
            if !folder.is_empty() {
                let pack_path = join(&folder, name);
                if Path::new(&pack_path).exists() {
                    let mut names: Vec<String> = Vec::new();
                    for entry in &input.tables {
                        if !names.contains(&entry.name) {
                            names.push(entry.name.clone());
                        }
                    }
                    // A pack that cannot be read leaves the hashes as they are (the TypeScript logs the error).
                    if let Ok((_, _, matching)) = get_table_files_for_pack_and_tables(ctx, call.scope, &pack_path, &names) {
                        for (table_name, tables) in names.iter().zip(&matching) {
                            let wanted = lower(table_name);
                            for table in tables.iter().filter(|table| {
                                let path = lower(&table.name);
                                path == wanted || path.starts_with(&format!("{wanted}\\"))
                            }) {
                                if !table.has_schema_rows() {
                                    continue;
                                }
                                for row in rows_of(call.scope, table) {
                                    vanilla_hashes.insert(row_hash(table, row, &columns));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut seen: HashSet<u64> = HashSet::new();
    let mut dupes: HashMap<usize, HashSet<usize>> = HashMap::new();
    for (index, entry) in input.tables.iter().enumerate() {
        if !entry.table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, &entry.table).to_vec();
        let mut found = HashSet::new();
        for (row_index, row) in rows.iter().enumerate() {
            let hash = row_hash(&entry.table, row, &columns);
            if against_vanilla && vanilla_hashes.contains(&hash) {
                found.insert(row_index);
                continue;
            }
            if !seen.insert(hash) {
                found.insert(row_index);
            }
        }
        if !found.is_empty() {
            dupes.insert(index, found);
        }
    }
    let mut tables = Vec::new();
    for (index, entry) in input.tables.iter().enumerate() {
        match dupes.get(&index) {
            Some(found) if entry.table.has_schema_rows() => {
                let rows = rows_of(call.scope, &entry.table).to_vec();
                let kept: Vec<Vec<RowCell>> = rows.into_iter().enumerate().filter(|(row_index, _)| !found.contains(row_index)).map(|(_, row)| row).collect();
                tables.push(with_rows(entry, kept));
            }
            _ => tables.push(Arc::clone(entry)),
        }
    }
    NodeResult::ok(Some(tables_payload(tables, &input)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyrb53_matches_the_typescript_hash() {
        // Values of `cyrb53` evaluated in Node.
        assert_eq!(cyrb53(""), CYRB_EMPTY);
        assert_eq!(cyrb53("a"), CYRB_A);
        assert_eq!(cyrb53("hello world"), CYRB_HELLO);
        assert_eq!(cyrb53("\u{1f600}x"), CYRB_EMOJI);
    }

    const CYRB_EMPTY: f64 = 3338908027751811.0;
    const CYRB_A: f64 = 7929297801672961.0;
    const CYRB_HELLO: f64 = 3259054761512980.0;
    const CYRB_EMOJI: f64 = 2322351786470054.0;

    use crate::tables::SchemaVersion;
    use crate::tables::Cell;
    use whmm_core::db::{CellValue, DbVersion};

    fn one_row_table(key: &str, hp: i32) -> (Arc<PackedTable>, Vec<RowCell>) {
        let json = Json::parse(
            r#"{"version":1,"fields":[{"name":"key","field_type":"StringU8","is_key":true,"is_reference":null},{"name":"hp","field_type":"I32","is_key":false,"is_reference":null}]}"#,
        )
        .unwrap();
        let parsed = DbVersion::from_json(&json.to_json_string()).unwrap();
        let row = vec![
            RowCell::Typed(Cell { field_index: 0, range: 0..0, value: CellValue::StringU8(key.into()) }),
            RowCell::Typed(Cell { field_index: 1, range: 0..0, value: CellValue::I32(hp) }),
        ];
        let table = Arc::new(PackedTable {
            name: "db\\t\\d".into(),
            file_size: 1,
            start_pos: 0,
            is_compressed: false,
            guid: None,
            version: Some(1),
            db_preamble: None,
            read_only: false,
            parse_error: None,
            table_schema: Some(Arc::new(SchemaVersion { json, parsed })),
            rows: Some(vec![row.clone()]),
            tail: Vec::new(),
            hand_built: false,
            payload: None,
            raw: None,
            entry_count: None,
        });
        (table, row)
    }

    fn conditions(text: &str) -> Vec<Condition> {
        active_conditions(Json::parse(text).unwrap().as_arr().unwrap()).unwrap().1
    }

    #[test]
    fn conditions_fold_left_with_the_preceding_operator_and_drop_unknown_columns() {
        let (table, row) = one_row_table("wh_inf", 100);
        let mut cache = RegexCache::default();
        // true OR false AND false: ((true OR false) AND false) = false, as there is no AND precedence.
        let folded = conditions(r#"[{"column":"key","value":"wh_inf","operator":"OR"},{"column":"hp","value":"1","operator":"AND"},{"column":"hp","value":"2","operator":"AND"}]"#);
        assert!(!matches_row(&table, &row, &folded, &mut cache));
        // A condition on a column the table lacks is dropped, so the row matches the remaining one.
        let dropped = conditions(r#"[{"column":"nope","value":"x","operator":"AND"},{"column":"key","value":"WH_INF","operator":"AND"}]"#);
        assert!(matches_row(&table, &row, &dropped, &mut cache));
        let none = conditions(r#"[{"column":"nope","value":"x","operator":"AND"}]"#);
        assert!(matches_row(&table, &row, &none, &mut cache));
        let negated = conditions(r#"[{"column":"key","value":"wh_inf","not":true,"operator":"AND"}]"#);
        assert!(!matches_row(&table, &row, &negated, &mut cache));
        let resolved_empty = conditions(r#"[{"column":"key","value":"","flowOptionResolvedEmpty":true,"operator":"AND"}]"#);
        assert!(!matches_row(&table, &row, &resolved_empty, &mut cache));
    }

    #[test]
    fn match_modes_lists_and_regexes() {
        let mut cache = RegexCache::default();
        assert!(matches_value("Infantry", "infantry", "full", &mut cache));
        assert!(!matches_value("Infantry", "infant", "full", &mut cache));
        assert!(matches_value("Infantry", "ANT", "partial", &mut cache));
        assert!(matches_value("cav", "inf\r\ncav", "full", &mut cache));
        assert!(matches_value("cav", "inf\n  cav  ", "full", &mut cache));
        assert!(matches_value("WH_Inf_2", "^wh_inf_\\d$", "regex", &mut cache));
        // An invalid pattern never matches.
        assert!(!matches_value("x", "(", "regex", &mut cache));
    }

    #[test]
    fn an_active_filter_row_needs_a_column_and_a_value_and_checks_the_value_type() {
        assert!(active_conditions(Json::parse(r#"[{"column":"","value":"x"},{"column":"a","value":"  "}]"#).unwrap().as_arr().unwrap()).unwrap().1.is_empty());
        let error = active_conditions(Json::parse(r#"[{"column":"a"}]"#).unwrap().as_arr().unwrap()).unwrap_err();
        assert_eq!(error, "Cannot read properties of undefined (reading 'trim')");
    }
}
