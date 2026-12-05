//! `referencelookup` and `reversereferencelookup` (`executeReferenceLookupNode`, `executeReverseReferenceLookupNode`,
//! `src/nodeExecutor.ts`).
//!
//! Reference Lookup collects the trimmed values of the columns of the input tables that reference the selected table and
//! keeps the rows of that table (read from the source packs, the base game pack added unless `includeBaseGame` is
//! `false`) whose key column holds one. Reverse Reference Lookup collects the `is_key` column values of the input and keeps
//! the rows of the selected table whose columns referencing the input table hold one; with no table selected it looks for
//! the single table of the packs that references the input table (it reads the schema of every `db\` table of every
//! pack for that, as a schema-only read: a partial file is not recorded).
//!
//! Hazards replicated on purpose:
//! * values are `String(cell.resolvedKeyValue || "").trim()`: a falsy cell (an empty string, a hand-built number 0) adds
//!   nothing, and the match is on the trimmed text;
//! * the key column of a referenced table is the first `is_key` field, else the first field; tables with no schema rows
//!   are kept whole by Reference Lookup and skipped by Reverse Reference Lookup;
//! * the reverse lookup's table identity is `connectedTableName` (a generated table keeps the name of the table it came
//!   from), else the first input table's name, with `db\` and everything after the folder stripped;
//! * more than one candidate for the auto-selection, or none, gives an empty selection; only one is used;
//! * Reference Lookup names its entries `db\<table>` and Reverse Reference Lookup the file (`db\<table>\<file>`);
//! * neither narrows taint: the result carries the input's taint and every read.
use std::collections::HashSet;
use std::sync::Arc;

use crate::context::FlowContext;
use crate::data::{FlowData, TableSelectionData};
use crate::executor::NodeCall;
use crate::js_coerce::js_trim;
use crate::json::{obj, Json};
use crate::model::NodeResult;
use crate::nodes::sources::base_pack_name;
use crate::nodes::tables::rows_of;
use crate::nodes::text::bare_table_name;
use crate::nodes::{config_field, get_node_config};
use crate::paths::join;
use crate::tables::{
    get_table_files_for_pack_and_tables, narrow_files_to_packs_with_tables, pack_index, read_pack_tables, resolve_effective_table_rows,
    EffectiveRowProvenance, PackedTable, RowCell, TableEntry,
};

type Outcome = NodeResult<FlowData>;

fn selection(source_files: Vec<Json>, tables: Vec<Arc<TableEntry>>) -> Outcome {
    NodeResult::ok(Some(FlowData::Tables(Arc::new(TableSelectionData { tables, source_files }))))
}

/// The input's `sourceFiles` with the base game pack appended when it exists and is not there already.
pub(crate) fn source_files_with_base(ctx: &FlowContext, input: &TableSelectionData, include_base_game: bool) -> Vec<Json> {
    let mut files = input.source_files.clone();
    if !include_base_game {
        return files;
    }
    let Some(pack_name) = base_pack_name(&ctx.env.app_data.current_game) else { return files };
    let folder = &ctx.env.data_folder;
    if folder.is_empty() {
        return files;
    }
    let path = join(folder, pack_name);
    if files.iter().any(|file| file.get("path").and_then(Json::as_str) == Some(path.as_str())) || !std::path::Path::new(&path).exists() {
        return files;
    }
    files.push(obj([("name", Json::Str(pack_name.into())), ("path", Json::Str(path)), ("loaded", Json::Bool(true))]));
    files
}

/// `field.is_reference[0] === table`.
fn references(field: &whmm_core::db::DbField, table: &str) -> bool {
    field.is_reference.as_ref().is_some_and(|reference| reference.first().is_some_and(|first| first == table))
}

/// `String(cell.resolvedKeyValue).trim()` of the first cell called `name`, when it is truthy and not blank.
fn trimmed_value(table: &PackedTable, row: &[RowCell], name: &str) -> Option<String> {
    let cell = table.find_cell(row, name)?;
    let text = table.key_text(cell);
    let trimmed = js_trim(&text);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn config_flags(call: &NodeCall<'_, FlowData>) -> Option<Json> {
    get_node_config(call.config, call.text_value).filter(Json::is_truthy)
}

fn text_of(parsed: &Option<Json>, key: &str) -> String {
    match config_field(parsed, key) {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    }
}

/// `executeReferenceLookupNode`.
pub fn reference_lookup(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(FlowData::Tables(input)) = call.input.one().cloned() else { return NodeResult::failure("Invalid input: Expected TableSelection data") };
    let Some(parsed) = config_flags(call).map(Some) else { return NodeResult::failure("Invalid node configuration") };
    let selected = text_of(&parsed, "selectedReferenceTable");
    let include_base_game = !matches!(config_field(&parsed, "includeBaseGame"), Some(Json::Bool(false)));
    let source_files = source_files_with_base(ctx, &input, include_base_game);
    if js_trim(&selected).is_empty() {
        return selection(source_files, Vec::new());
    }

    let mut values: HashSet<String> = HashSet::new();
    for entry in &input.tables {
        let table = &entry.table;
        if !table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, table);
        let Some(schema) = &table.table_schema else { continue };
        for field in schema.parsed.fields.iter().filter(|field| references(field, &selected)) {
            for row in rows {
                if let Some(value) = trimmed_value(table, row, &field.name) {
                    values.insert(value);
                }
            }
        }
    }
    if values.is_empty() {
        return selection(source_files, Vec::new());
    }

    let table_name = if selected.starts_with("db\\") { selected.clone() } else { format!("db\\{selected}") };
    let mut found: Vec<Arc<TableEntry>> = Vec::new();
    for file in narrow_files_to_packs_with_tables(ctx, &source_files, std::slice::from_ref(&table_name)) {
        if !file.get("loaded").is_some_and(Json::is_truthy) {
            continue;
        }
        let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
        let Ok((source_name, source_path, matching)) = get_table_files_for_pack_and_tables(ctx, call.scope, path, std::slice::from_ref(&table_name)) else { continue };
        for table in matching.into_iter().next().unwrap_or_default() {
            found.push(Arc::new(TableEntry {
                name: table_name.clone(),
                file_name: table.name.clone(),
                source_name: source_name.clone(),
                source_path: source_path.clone(),
                table,
                adjusted: None,
                output: None,
            }));
        }
    }
    let effective = resolve_effective_table_rows(&found, &mut EffectiveRowProvenance::default());

    let mut kept: Vec<Arc<TableEntry>> = Vec::new();
    for entry in effective {
        let table = &entry.table;
        let Some(schema) = table.table_schema.clone().filter(|_| table.rows.is_some()) else {
            kept.push(entry);
            continue;
        };
        let Some(key_field) = schema.parsed.fields.iter().find(|field| field.is_key).or_else(|| schema.parsed.fields.first()) else { continue };
        let rows = rows_of(call.scope, table);
        let matched: Vec<Vec<RowCell>> = rows.iter().filter(|row| trimmed_value_exact(table, row, &key_field.name).is_some_and(|value| values.contains(&value))).cloned().collect();
        if !matched.is_empty() {
            kept.push(Arc::new(TableEntry {
                name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::new(table.with_rows(Some(matched))),
                adjusted: None,
                output: None,
            }));
        }
    }
    selection(source_files, kept)
}

/// `String(keyCell.resolvedKeyValue || "").trim()` (blank values are kept: only the match decides).
fn trimmed_value_exact(table: &PackedTable, row: &[RowCell], name: &str) -> Option<String> {
    let cell = table.find_cell(row, name)?;
    Some(js_trim(&table.key_text(cell)).to_string())
}

/// `executeReverseReferenceLookupNode`.
pub fn reverse_reference_lookup(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let Some(FlowData::Tables(input)) = call.input.one().cloned() else { return NodeResult::failure("Invalid input: Expected TableSelection data") };
    let Some(parsed) = config_flags(call).map(Some) else { return NodeResult::failure("Invalid node configuration") };
    let mut selected = text_of(&parsed, "selectedReverseTable");
    let include_base_game = !matches!(config_field(&parsed, "includeBaseGame"), Some(Json::Bool(false)));
    let source_files = source_files_with_base(ctx, &input, include_base_game);

    // The identity of the input table: a generated table keeps the name of the table it came from.
    let connected = text_of(&parsed, "connectedTableName");
    let mut input_table = bare_table_name(js_trim(&connected));
    if let Some(first) = input.tables.first() {
        if input_table.is_empty() {
            input_table = bare_table_name(&first.name);
        }
    }

    if js_trim(&selected).is_empty() && !input_table.is_empty() {
        let mut options: Vec<String> = Vec::new();
        for file in narrow_files_to_packs_with_tables(ctx, &source_files, &["db\\".to_string()]) {
            if !file.get("loaded").is_some_and(Json::is_truthy) {
                continue;
            }
            let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
            let Ok(index) = pack_index(ctx, path) else { continue };
            let mut names: Vec<String> = Vec::new();
            for indexed in &index.files {
                if indexed.name.starts_with("db\\") {
                    let base = bare_table_name(&indexed.name);
                    if !names.contains(&base) {
                        names.push(base);
                    }
                }
            }
            for name in names {
                let table_to_read = format!("db\\{name}");
                let Ok((_, matching)) = read_pack_tables(ctx, path, std::slice::from_ref(&table_to_read)) else { continue };
                let references_input = matching.into_iter().next().unwrap_or_default().iter().any(|table| {
                    table.table_schema.as_ref().is_some_and(|schema| schema.parsed.fields.iter().any(|field| references(field, &input_table)))
                });
                if references_input && !options.contains(&name) {
                    options.push(name);
                }
            }
        }
        match options.len() {
            1 => selected = options.remove(0),
            0 => return selection(source_files, Vec::new()),
            _ => {}
        }
    }
    if js_trim(&selected).is_empty() {
        return selection(source_files, Vec::new());
    }

    let mut keys: HashSet<String> = HashSet::new();
    for entry in &input.tables {
        let table = &entry.table;
        if !table.has_schema_rows() {
            continue;
        }
        if input_table.is_empty() {
            input_table = bare_table_name(&entry.name);
        }
        let rows = rows_of(call.scope, table);
        let Some(schema) = &table.table_schema else { continue };
        for field in schema.parsed.fields.iter().filter(|field| field.is_key) {
            for row in rows {
                if let Some(value) = trimmed_value(table, row, &field.name) {
                    keys.insert(value);
                }
            }
        }
    }
    if keys.is_empty() {
        return selection(source_files, Vec::new());
    }

    let table_name = if selected.starts_with("db\\") { selected.clone() } else { format!("db\\{selected}") };
    let mut found: Vec<Arc<TableEntry>> = Vec::new();
    for file in narrow_files_to_packs_with_tables(ctx, &source_files, std::slice::from_ref(&table_name)) {
        if !file.get("loaded").is_some_and(Json::is_truthy) {
            continue;
        }
        let Some(path) = file.get("path").and_then(Json::as_str) else { continue };
        let Ok((source_name, source_path, matching)) = get_table_files_for_pack_and_tables(ctx, call.scope, path, std::slice::from_ref(&table_name)) else { continue };
        for table in matching.into_iter().next().unwrap_or_default() {
            if !table.has_schema_rows() {
                continue;
            }
            found.push(Arc::new(TableEntry {
                name: table.name.clone(),
                file_name: table.name.clone(),
                source_name: source_name.clone(),
                source_path: source_path.clone(),
                table,
                adjusted: None,
                output: None,
            }));
        }
    }
    let effective = resolve_effective_table_rows(&found, &mut EffectiveRowProvenance::default());

    let mut kept: Vec<Arc<TableEntry>> = Vec::new();
    for entry in effective {
        let table = &entry.table;
        let Some(schema) = table.table_schema.clone().filter(|_| table.rows.is_some()) else { continue };
        let columns: Vec<&str> = schema.parsed.fields.iter().filter(|field| references(field, &input_table)).map(|field| field.name.as_str()).collect();
        let rows = rows_of(call.scope, table);
        if columns.is_empty() {
            continue;
        }
        let matched: Vec<Vec<RowCell>> = rows
            .iter()
            .filter(|row| columns.iter().any(|name| trimmed_value(table, row, name).is_some_and(|value| keys.contains(&value))))
            .cloned()
            .collect();
        if !matched.is_empty() {
            kept.push(Arc::new(TableEntry {
                name: entry.name.clone(),
                file_name: entry.file_name.clone(),
                source_name: entry.source_name.clone(),
                source_path: entry.source_path.clone(),
                table: Arc::new(table.with_rows(Some(matched))),
                adjusted: None,
                output: None,
            }));
        }
    }
    selection(source_files, kept)
}
