//! Writer nodes: `savechanges` (`executeSaveChangesNode`, `src/nodeExecutor.ts`: a TableSelection, a Text and a
//! ChangedColumnSelection input) and `dumptotsv` (`executeDumpToTSVNode`).
//!
//! The output location, the file names (random suffix from the injected stream, local time from the injected clock),
//! the merge into an earlier output pack and the pack bytes follow TypeScript: `whmm_flows` when the node carries a
//! `flowExecutionId` and `data` otherwise (a Text and a ChangedColumnSelection save always go to `whmm_flows`); the
//! pack is written sorted and uncompressed by `write_pack_sorted`, through a temporary file and a rename (accepted
//! difference D-ATOMIC: the bytes are the same, the way they get there is not). A manual run returns the paths
//! `openSavedFileForManualRun` would open instead of opening them.
//!
//! **B14 (replicated):** the ChangedColumnSelection save has no `try`/`catch`, so a write or merge error is the node's
//! error as it is (no `Failed to save pack file:` prefix), it ignores `replacedPackPaths`, and a selection in which no
//! table had a schema writes an empty pack. The Text save never merges: it writes one entry over the pack.
//!
//! **D-B12 (accepted difference):** Dump to TSV fails the node when the joined path leaves the game folder; TypeScript
//! writes wherever `path.join` points. A dump is written in place (`fs.writeFileSync`), as TypeScript does.
use std::sync::Arc;

use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};

use crate::changed::SourceTable;
use crate::context::{FlowContext, OpenRequest};
use crate::data::{ColumnTable, FlowData};
use crate::executor::NodeCall;
use crate::json::{obj, Json};
use crate::model::{InputData, NodeResult};
use crate::nodes::tables::rows_of;
use crate::nodes::{config_field, get_node_config};
use crate::output::{merge_output_pack_files, random_suffix, serialize_out_file, OutFile};
use crate::paths::join;
use crate::tables::{partial_source, PackedTable, RowCell};
use crate::taint::SinkTableEntry;

type Outcome = Result<NodeResult<FlowData>, String>;

fn text_field(parsed: &Option<Json>, key: &str) -> String {
    match config_field(parsed, key) {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    }
}

/// `value ?? false`.
fn flag_field(parsed: &Option<Json>, key: &str) -> bool {
    match config_field(parsed, key) {
        None | Some(Json::Null) => false,
        Some(value) => value.is_truthy(),
    }
}

fn refusal(message: String) -> NodeResult<FlowData> {
    NodeResult { partial_save_refusal: true, ..NodeResult::failure(message) }
}

/// `format(new Date(), "ddMMyy_HHmmss")`.
fn short_timestamp(ctx: &FlowContext) -> String {
    let (year, month, day, hour, minute, second, _) = ctx.determinism.clock.local_fields();
    format!("{day:02}{month:02}{:02}_{hour:02}{minute:02}{second:02}", year % 100)
}

/// `buildFlowOutputPackBaseName`.
fn flow_output_pack_base_name(flow_execution_id: &str) -> String {
    let bytes = flow_execution_id.as_bytes();
    let is_timestamp = bytes.len() == 19
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 | 13 | 16 => *byte == b'-',
            10 => *byte == b'_',
            _ => byte.is_ascii_digit(),
        });
    if is_timestamp {
        let (date, time) = flow_execution_id.split_once('_').unwrap_or((flow_execution_id, ""));
        let reversed: String = date.split('-').rev().collect();
        let date_part: String = reversed.chars().skip(2).collect();
        return format!("dbflow_{date_part}_{}", time.replace('-', ""));
    }
    format!("dbflow_{}", flow_execution_id.replace(['-', ':'], ""))
}

fn save_result(saved_to: &str, message: String, replaced: Option<&[String]>) -> Json {
    let mut pairs = vec![
        ("type", Json::Str("SaveResult".into())),
        ("savedTo", Json::Str(saved_to.to_string())),
        ("format", Json::Str("pack".into())),
        ("message", Json::Str(message)),
    ];
    if let Some(paths) = replaced {
        pairs.push(("replacedPackPaths", Json::Arr(paths.iter().map(|path| Json::Str(path.clone())).collect())));
    }
    obj_of(pairs)
}

fn obj_of(pairs: Vec<(&str, Json)>) -> Json {
    crate::nodes::object_of(pairs)
}

/// Serialises and writes `files` as one pack at `path` (merged files already in place).
fn write_pack(ctx: &FlowContext, path: &str, files: &[OutFile], movie: bool) -> Result<(), String> {
    let mut entries: Vec<PackWriteEntry> = Vec::with_capacity(files.len());
    for file in files {
        entries.push(PackWriteEntry::buffer(file.name(), serialize_out_file(file)?, false));
    }
    let game = PackGame::from_id(&ctx.env.app_data.current_game).ok_or_else(|| "Unknown game".to_string())?;
    write_pack_sorted(path, game, entries, &[], if movie { PackType::Movie } else { PackType::Mod }).map_err(|error| error.0)
}

fn ask_to_open(ctx: &mut FlowContext, path: &str, in_viewer: bool, in_windows: bool) {
    if ctx.is_manual_run && (in_viewer || in_windows) {
        ctx.opens.push(OpenRequest { path: path.to_string(), in_viewer, in_windows });
    }
}

/// `fs.existsSync` then `guardedMkdir` (recursive).
fn ensure_dir(dir: &str) -> Result<(), String> {
    if std::path::Path::new(dir).exists() {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())
}

/// The text of a Node `fs` error for the cases the flows meet.
fn fs_error(error: &std::io::Error, path: &str) -> String {
    match error.kind() {
        std::io::ErrorKind::NotFound => format!("ENOENT: no such file or directory, open '{path}'"),
        std::io::ErrorKind::PermissionDenied => format!("EACCES: permission denied, open '{path}'"),
        _ => error.to_string(),
    }
}

/// `executeSaveChangesNode`.
pub fn save_changes(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    // Several ChangedColumnSelection inputs are merged first (`executeMergeChangesNode`).
    let merged: Option<FlowData> = if matches!(call.input, InputData::List(_)) {
        let result = crate::nodes::numeric::merge_changes(call);
        if !result.success {
            return Ok(result);
        }
        result.data
    } else {
        None
    };
    let data: Option<FlowData> = merged.or_else(|| call.input.one().cloned());

    let parsed = get_node_config(call.config, call.text_value).filter(Json::is_truthy);
    let (pack_name, packed_file_name, flow_execution_id, open_in_windows, open_in_viewer, save_as_movie) = match &parsed {
        Some(_) => (
            text_field(&parsed, "packName"),
            text_field(&parsed, "packedFileName"),
            text_field(&parsed, "flowExecutionId"),
            flag_field(&parsed, "openInWindows"),
            flag_field(&parsed, "openInViewer"),
            flag_field(&parsed, "saveAsMoviePack"),
        ),
        None => (String::new(), String::new(), String::new(), false, false, false),
    };

    match data {
        Some(FlowData::Tables(input)) => save_tables(ctx, call, &input, &pack_name, &flow_execution_id, open_in_windows, open_in_viewer, save_as_movie),
        Some(FlowData::Changed(changed)) => save_changed(ctx, call, &changed, &pack_name, &flow_execution_id, open_in_windows, open_in_viewer, save_as_movie),
        Some(FlowData::Json(json)) if json.get("type").and_then(Json::as_str) == Some("Text") => {
            save_text(ctx, call, &json, &pack_name, &packed_file_name, open_in_windows, open_in_viewer, save_as_movie)
        }
        _ => Ok(NodeResult::failure("Invalid input: Expected ChangedColumnSelection, TableSelection, or Text data")),
    }
}

/// `executeSaveTextNode`.
#[allow(clippy::too_many_arguments)]
fn save_text(
    ctx: &mut FlowContext,
    call: &mut NodeCall<'_, FlowData>,
    input: &Json,
    pack_name: &str,
    packed_file_name: &str,
    open_in_windows: bool,
    open_in_viewer: bool,
    save_as_movie: bool,
) -> Outcome {
    if let Err(refused) = call.scope.clear_whole_sink("Save Changes (text)") {
        return Ok(refusal(refused.message));
    }
    let timestamp = short_timestamp(ctx);
    let base = if pack_name.is_empty() { format!("textflow_{timestamp}") } else { pack_name.to_string() };
    let file_name = if packed_file_name.is_empty() { format!("output_{timestamp}.txt") } else { packed_file_name.to_string() };
    let text = match input.get("text") {
        Some(value) if value.is_truthy() => value.to_js_string(),
        _ => String::new(),
    };
    let flows_dir = join(&ctx.env.game_path, "whmm_flows");
    let pack_path = join(&flows_dir, &format!("{base}.pack"));
    let attempt = (|| -> Result<(), String> {
        ensure_dir(&flows_dir)?;
        let game = PackGame::from_id(&ctx.env.app_data.current_game).ok_or_else(|| "Unknown game".to_string())?;
        let entry = PackWriteEntry::buffer(file_name.clone(), text.clone().into_bytes(), false);
        write_pack_sorted(&pack_path, game, vec![entry], &[], if save_as_movie { PackType::Movie } else { PackType::Mod }).map_err(|error| error.0)
    })();
    match attempt {
        Ok(()) => {
            ask_to_open(ctx, &pack_path, open_in_viewer, open_in_windows);
            Ok(NodeResult::ok(Some(FlowData::Json(obj([
                ("type", Json::Str("SaveResult".into())),
                ("savedTo", Json::Str(pack_path)),
                ("format", Json::Str("text".into())),
                ("fileName", Json::Str(file_name)),
                ("message", Json::Str(format!("Successfully saved text file to {base}.pack"))),
            ])))))
        }
        Err(message) => Ok(NodeResult::failure(format!("Failed to save text file: {message}"))),
    }
}

/// The Changed save's view of a column's table: partial, schema-backed, and what to write.
fn changed_file(column: &ColumnTable, name: String) -> Option<OutFile> {
    let base = column.source_table.base();
    let field_count = base.table_schema.as_ref()?.parsed.fields.len();
    Some(match &column.source_table {
        SourceTable::Plain(table) => OutFile::Table { name, table: Arc::clone(table), version: table.version, field_count },
        SourceTable::Adjusted(table) => OutFile::Cells { name, cells: Arc::new(table.cells_json()), version: base.version, field_count },
    })
}

/// The ChangedColumnSelection branch of `executeSaveChangesNode`.
#[allow(clippy::too_many_arguments)]
fn save_changed(
    ctx: &mut FlowContext,
    call: &mut NodeCall<'_, FlowData>,
    changed: &crate::changed::ChangedData,
    pack_name: &str,
    flow_execution_id: &str,
    open_in_windows: bool,
    open_in_viewer: bool,
    save_as_movie: bool,
) -> Outcome {
    // The whole payload is checked, before any pack is created, merged or written.
    if let Err(refused) = call.scope.clear_whole_sink("Save Changes") {
        return Ok(refusal(refused.message));
    }
    let mut to_save: Vec<OutFile> = Vec::new();
    for column in &changed.adjusted.columns {
        let base = column.source_table.base();
        if base.read_only || base.parse_error.is_some() {
            let from = if column.source_path.is_empty() { String::new() } else { format!(" from {}", column.source_path) };
            let reason = base.parse_error.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| "table is read-only".to_string());
            return Ok(refusal(format!("Cannot save changes from partial table '{}'{from}: {reason}", base.name)));
        }
        if !base.has_schema_rows() {
            continue;
        }
        let suffix = random_suffix(ctx.determinism.rng.next_f64());
        let db_file_name = match column.file_name.rfind('\\') {
            Some(last) => {
                let vanilla = ctx.env.app_data.all_vanilla_pack_names.contains(&column.source_name);
                format!("{}{}{}_{suffix}", &column.file_name[..=last], if vanilla { "" } else { "!" }, &column.file_name[last + 1..])
            }
            None => format!("!{}_{suffix}", column.file_name),
        };
        if let Some(file) = changed_file(column, db_file_name) {
            to_save.push(file);
        }
    }
    let base = if !pack_name.is_empty() {
        pack_name.to_string()
    } else if !flow_execution_id.is_empty() {
        flow_output_pack_base_name(flow_execution_id)
    } else {
        format!("dbflow_{}", short_timestamp(ctx))
    };
    let flows_dir = join(&ctx.env.game_path, "whmm_flows");
    ensure_dir(&flows_dir)?;
    let pack_path = join(&flows_dir, &format!("{base}.pack"));
    // No try/catch around any of this (B14): an error is the node's error.
    let files = merge_output_pack_files(ctx, &pack_path, to_save)?;
    write_pack(ctx, &pack_path, &files, save_as_movie)?;
    ask_to_open(ctx, &pack_path, open_in_viewer, open_in_windows);
    Ok(NodeResult::ok(Some(FlowData::Json(save_result(&pack_path, format!("Successfully saved to {pack_path}"), None)))))
}

/// The TableSelection branch of `executeSaveChangesNode`.
#[allow(clippy::too_many_arguments)]
fn save_tables(
    ctx: &mut FlowContext,
    call: &mut NodeCall<'_, FlowData>,
    input: &Arc<crate::data::TableSelectionData>,
    pack_name: &str,
    flow_execution_id: &str,
    open_in_windows: bool,
    open_in_viewer: bool,
    save_as_movie: bool,
) -> Outcome {
    // Before anything is created or merged.
    let entries: Vec<SinkTableEntry> = input
        .tables
        .iter()
        .map(|table| SinkTableEntry {
            name: Some(table.name.clone()),
            file_name: Some(table.file_name.clone()),
            output_file_name: table.output.as_ref().and_then(|output| output.file_name.clone()),
            raw: table.output.as_ref().is_some_and(|output| output.file_name.as_ref().is_some_and(|name| !name.is_empty())) && table.table.raw.is_some(),
            source_pack: Some(table.source_path.clone()).filter(|path| !path.is_empty()),
            packed_file_name: Some(table.table.name.clone()),
        })
        .collect();
    if let Err(refused) = call.scope.clear_table_selection_sink("Save Changes", &entries) {
        return Ok(refusal(refused.message));
    }

    struct Pending {
        table_name: String,
        table: Arc<PackedTable>,
        prefix: Option<String>,
        suffix: Option<String>,
    }
    enum Item {
        /// A raw payload whose path the game cares about, written verbatim.
        Raw(String, Arc<Vec<u8>>),
        Table(Pending),
    }
    let mut pending: Vec<Item> = Vec::new();
    // `replacedPackPaths`: a Set, in the order the entries reach the output.
    let mut replaced: Vec<String> = Vec::new();
    for table in &input.tables {
        if let (Some(output), Some(raw)) = (&table.output, &table.table.raw) {
            if let Some(name) = output.file_name.as_ref().filter(|name| !name.is_empty()) {
                pending.push(Item::Raw(name.clone(), Arc::clone(raw)));
                if let Some(path) = output.replaces_source_pack_path.as_ref().filter(|path| !path.is_empty()) {
                    if !replaced.contains(path) {
                        replaced.push(path.clone());
                    }
                }
                continue;
            }
        }
        if table.table.read_only || table.table.parse_error.is_some() {
            let from = if table.source_path.is_empty() { String::new() } else { format!(" from {}", table.source_path) };
            let reason = table.table.parse_error.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| "table is read-only".to_string());
            return Ok(refusal(format!("Cannot save partial table '{}'{from}: {reason}", table.table.name)));
        }
        if !table.table.has_schema_rows() {
            continue;
        }
        pending.push(Item::Table(Pending {
            table_name: table.name.clone(),
            table: Arc::clone(&table.table),
            prefix: table.output.as_ref().and_then(|output| output.output_path_prefix.clone()),
            suffix: table.output.as_ref().and_then(|output| output.output_path_suffix.clone()),
        }));
    }

    // Empty output is a valid outcome for guarded edits.
    if pending.is_empty() {
        if let Err(refused) = call.scope.assert_empty_save_is_not_partial("Save Changes") {
            return Ok(refusal(refused.message));
        }
        return Ok(NodeResult::ok(Some(FlowData::Json(save_result("", "No changes to save".to_string(), Some(&[]))))));
    }

    // A replacement keeps the original's file name: the launcher drops the original path and loads this output in its
    // place, so a configured name would make it a differently named mod. Several different names fall back to the rest.
    let mut replacement_names: Vec<(String, String)> = Vec::new();
    for path in &replaced {
        let file_name = path.rsplit(['\\', '/']).next().unwrap_or(path.as_str());
        let base = if file_name.len() >= 5 && file_name[file_name.len() - 5..].eq_ignore_ascii_case(".pack") { &file_name[..file_name.len() - 5] } else { file_name };
        if base.is_empty() {
            continue;
        }
        let key = whmm_core::js::lower(base);
        match replacement_names.iter_mut().find(|(existing, _)| *existing == key) {
            Some(slot) => slot.1 = base.to_string(),
            None => replacement_names.push((key, base.to_string())),
        }
    }
    let pack_base_name = if replacement_names.len() == 1 {
        replacement_names[0].1.clone()
    } else if !pack_name.is_empty() {
        pack_name.to_string()
    } else if !flow_execution_id.is_empty() {
        format!("node_graph_output_{flow_execution_id}")
    } else {
        let (year, month, day, hour, minute, second, _) = ctx.determinism.clock.local_fields();
        format!("node_graph_output_{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
    };

    // `db\<table>\<pack>_<suffix>`: one `Math.random()` per generated name, in order (a raw payload is named already).
    let mut to_save: Vec<OutFile> = Vec::new();
    for item in pending {
        match item {
            Item::Raw(name, bytes) => to_save.push(OutFile::Raw { name, bytes }),
            Item::Table(item) => {
                let suffix = random_suffix(ctx.determinism.rng.next_f64());
                let table_name = if item.table_name.is_empty() { "unknown_table" } else { item.table_name.strip_prefix("db\\").unwrap_or(&item.table_name) };
                let field_count = item.table.table_schema.as_ref().map_or(0, |schema| schema.parsed.fields.len());
                let version = item.table.version;
                // A table carrying `outputPathPrefix` is not a db table (a generated loc): it names its own folder and extension.
                let name = match item.prefix.as_deref().filter(|prefix| !prefix.is_empty()) {
                    Some(prefix) => format!("{prefix}{pack_base_name}_{suffix}{}", item.suffix.as_deref().unwrap_or("")),
                    None => format!("db\\{table_name}\\{pack_base_name}_{suffix}"),
                };
                to_save.push(OutFile::Table { name, table: item.table, version, field_count });
            }
        }
    }

    let output_dir = join(&ctx.env.game_path, if flow_execution_id.is_empty() { "data" } else { "whmm_flows" });
    let pack_file_path = join(&output_dir, &format!("{pack_base_name}.pack"));
    let comparable = |path: &str| crate::paths::resolve(path).replace('/', "\\").to_lowercase();
    if replaced.iter().any(|source| comparable(source) == comparable(&pack_file_path)) {
        return Ok(NodeResult::failure(format!(
            "Cannot write the replacement to {pack_file_path} because that would overwrite its source pack. Run the flow when starting the game or move the original pack out of data first."
        )));
    }
    ensure_dir(&output_dir)?;

    let attempt = (|| -> Result<usize, String> {
        let files = merge_output_pack_files(ctx, &pack_file_path, to_save)?;
        write_pack(ctx, &pack_file_path, &files, save_as_movie)?;
        Ok(files.len())
    })();
    match attempt {
        Ok(count) => {
            ask_to_open(ctx, &pack_file_path, open_in_viewer, open_in_windows);
            let mut message = format!("Successfully saved {count} table(s) to {pack_file_path}");
            if !replaced.is_empty() {
                // At game start the mod list drops these automatically; a manual run has no mod list, so say it.
                let names: Vec<&str> = replaced.iter().map(|path| crate::paths::basename(path)).collect();
                message.push_str(&format!(". Replaces {}", names.join(", ")));
                if flow_execution_id.is_empty() {
                    message.push_str(" - disable the original when loading this pack manually");
                }
            }
            Ok(NodeResult::ok(Some(FlowData::Json(save_result(&pack_file_path, message, Some(&replaced))))))
        }
        Err(message) => {
            let mut failure = NodeResult::failure(format!("Failed to save pack file: {message}"));
            // The merge and the in-place write may already have left a truncated file under the original's name.
            if !replaced.is_empty() {
                failure.failed_replacement_save = Some(crate::model::FailedReplacementSave { output_path: pack_file_path, replaced_pack_paths: replaced });
            }
            Ok(failure)
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Dump to TSV

/// `String(cell.resolvedKeyValue ?? "")` of a decoded or hand-built cell.
fn resolved_or_empty(table: &PackedTable, cell: &RowCell) -> String {
    match cell {
        RowCell::Synth(cell) => match cell.0.get("resolvedKeyValue") {
            None | Some(Json::Null) => String::new(),
            Some(value) => value.to_js_string(),
        },
        typed => table.resolved(typed),
    }
}

fn tsv_value(text: &str) -> String {
    text.replace(['\t', '\n'], " ")
}

/// Whether `path` (joined onto `game_path`) is still inside it.
fn inside_game_folder(game_path: &str, path: &str) -> bool {
    let root = join(game_path, "").to_lowercase().replace('/', "\\");
    let target = path.to_lowercase().replace('/', "\\");
    let root = root.trim_end_matches('\\');
    target == root || target.starts_with(&format!("{root}\\"))
}

fn filename_and_open(call: &NodeCall<'_, FlowData>) -> (String, bool) {
    match get_node_config(call.config, call.text_value).filter(Json::is_truthy) {
        Some(config) => {
            let parsed = Some(config);
            (text_field(&parsed, "filename"), flag_field(&parsed, "openInWindows"))
        }
        None => (call.text_value.to_string(), false),
    }
}

fn dump_file_name(ctx: &FlowContext, filename: String, prefix: &str) -> String {
    let mut name = if filename.is_empty() {
        let iso = ctx.determinism.clock.iso_string();
        format!("{prefix}_{}.tsv", iso.chars().take(19).collect::<String>().replace(':', "-"))
    } else {
        filename
    };
    if !name.ends_with(".tsv") {
        name.push_str(".tsv");
    }
    name
}

/// `executeDumpToTSVNode`.
pub fn dump_to_tsv(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    match call.input.one() {
        Some(FlowData::Changed(changed)) => {
            let changed = Arc::clone(changed);
            dump_changed(ctx, call, changed)
        }
        Some(FlowData::Tables(input)) => {
            let input = Arc::clone(input);
            dump_tables(ctx, call, input)
        }
        _ => Ok(NodeResult::failure("Invalid input: Expected TableSelection or ChangedColumnSelection data")),
    }
}

fn dump_changed(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>, changed: Arc<crate::changed::ChangedData>) -> Outcome {
    let passthrough = FlowData::Changed(Arc::clone(&changed));
    if changed.adjusted.columns.is_empty() {
        return Ok(NodeResult::ok(Some(passthrough)));
    }
    let mut lines: Vec<String> = Vec::new();
    for column in &changed.adjusted.columns {
        let base = column.source_table.base();
        if !base.has_schema_rows() {
            continue;
        }
        let table_rows: Vec<Vec<(String, String)>> = match &column.source_table {
            SourceTable::Plain(table) => rows_of(call.scope, table)
                .iter()
                .map(|row| row.iter().enumerate().map(|(index, cell)| (table.cell_name(index, cell).to_string(), resolved_or_empty(table, cell))).collect())
                .collect(),
            SourceTable::Adjusted(adjusted) => {
                if base.is_partial() {
                    call.scope.record_partial_file(partial_source(base, None));
                }
                adjusted
                    .rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .enumerate()
                            .map(|(index, cell)| (adjusted.cell_name(index, cell).to_string(), adjusted.resolved(cell)))
                            .collect()
                    })
                    .collect()
            }
        };
        if !table_rows.is_empty() && lines.is_empty() {
            lines.push(table_rows[0].iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join("\t"));
        }
        for row in &table_rows {
            lines.push(row.iter().map(|(_, value)| tsv_value(value)).collect::<Vec<_>>().join("\t"));
        }
    }
    let (filename, open) = filename_and_open(call);
    let filename = dump_file_name(ctx, filename, "changed_columns_dump");
    let output_path = join(&ctx.env.game_path, &filename);
    // Checked after the rows were read (a read records its partial files) and before the write.
    if let Err(refused) = call.scope.clear_whole_sink("Dump to TSV") {
        return Ok(refusal(refused.message));
    }
    if !inside_game_folder(&ctx.env.game_path, &output_path) {
        return Ok(NodeResult::failure(format!("Dump to TSV: the output path {output_path} is outside the game folder")));
    }
    std::fs::write(&output_path, lines.join("\n")).map_err(|error| fs_error(&error, &output_path))?;
    if open {
        ctx.opens.push(OpenRequest { path: output_path, in_viewer: false, in_windows: true });
    }
    Ok(NodeResult::ok(Some(passthrough)))
}

fn dump_tables(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>, input: Arc<crate::data::TableSelectionData>) -> Outcome {
    if input.tables.is_empty() {
        return Ok(NodeResult::ok(Some(FlowData::Tables(Arc::new(crate::data::TableSelectionData { tables: Vec::new(), source_files: input.source_files.clone() })))));
    }
    let (filename, open) = filename_and_open(call);
    let filename = dump_file_name(ctx, filename, "table_dump");
    let mut lines: Vec<String> = Vec::new();
    for entry in &input.tables {
        if !entry.table.has_schema_rows() {
            continue;
        }
        let rows = rows_of(call.scope, &entry.table);
        if !rows.is_empty() && lines.is_empty() {
            lines.push(rows[0].iter().enumerate().map(|(index, cell)| entry.table.cell_name(index, cell)).collect::<Vec<_>>().join("\t"));
        }
        for row in rows {
            lines.push(row.iter().map(|cell| tsv_value(&entry.table.key_text(cell))).collect::<Vec<_>>().join("\t"));
        }
    }
    let passthrough = || NodeResult::ok(Some(FlowData::Tables(Arc::clone(&input))));
    if lines.is_empty() {
        return Ok(passthrough());
    }
    let output_path = join(&ctx.env.game_path, &filename);
    if let Err(refused) = call.scope.clear_whole_sink("Dump to TSV") {
        return Ok(refusal(refused.message));
    }
    if !inside_game_folder(&ctx.env.game_path, &output_path) {
        return Ok(NodeResult::failure(format!("Dump to TSV: the output path {output_path} is outside the game folder")));
    }
    if let Err(error) = std::fs::write(&output_path, lines.join("\n")) {
        return Ok(NodeResult::failure(fs_error(&error, &output_path)));
    }
    if open {
        ctx.opens.push(OpenRequest { path: output_path, in_viewer: false, in_windows: true });
    }
    Ok(passthrough())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AppData, FlowEnvironment, RunKind};
    use crate::data::TableSelectionData;
    use crate::determinism::Determinism;
    use crate::model::{FlowPayload, InputData};
    use crate::tables::{typed_cells, Cell, PackedTable, SchemaVersion, TableEntry};
    use crate::taint::{InputTaint, TaintScope};
    use whmm_core::db::{CellValue, DbVersion};

    fn table_entry() -> Arc<TableEntry> {
        let json = Json::parse(r#"{"version":1,"fields":[{"name":"key","field_type":"StringU8","is_key":true,"is_reference":null},{"name":"hp","field_type":"I32","is_key":false,"is_reference":null}]}"#).unwrap();
        let parsed = DbVersion::from_json(&json.to_json_string()).unwrap();
        let rows = vec![vec![
            Cell { field_index: 0, range: 0..0, value: CellValue::StringU8("a".into()) },
            Cell { field_index: 1, range: 0..0, value: CellValue::I32(7) },
        ]];
        Arc::new(TableEntry {
            name: "db\\units_tables".into(),
            file_name: "db\\units_tables\\data__".into(),
            source_name: "m.pack".into(),
            source_path: "M\\m.pack".into(),
            adjusted: None,
            output: None,
            table: Arc::new(PackedTable {
                name: "db\\units_tables\\data__".into(),
                file_size: 1,
                start_pos: 0,
                is_compressed: false,
                guid: None,
                version: Some(1),
                db_preamble: None,
                read_only: false,
                parse_error: None,
                table_schema: Some(Arc::new(SchemaVersion { json, parsed })),
                rows: Some(typed_cells(rows)),
                tail: Vec::new(),
            hand_built: false,
                payload: None,
                raw: None,
                entry_count: None,
            }),
        })
    }

    fn context(game: &str, kind: RunKind) -> FlowContext {
        let env = Arc::new(FlowEnvironment {
            kind,
            game_path: game.to_string(),
            data_folder: String::new(),
            mods_folder: String::new(),
            app_data: AppData { current_game: "wh3".into(), enabled_mods: vec![], all_mods: vec![], all_vanilla_pack_names: vec![], modders_prefix: String::new() },
            schemas: Json::Null,
            default_table_versions: Json::Null,
            mod_load_order: Vec::new(),
            native_patch_packs: Vec::new(),
            deep_clone_references: Json::Null,
            vanilla_db_cache_path: None,
            vanilla_pack_index: None,
            onnx_runtime_path: None,
        });
        FlowContext::new(env, Determinism::from_spec(None, 0).unwrap())
    }

    fn save(ctx: &mut FlowContext, config: &str) -> NodeResult<FlowData> {
        let input = InputData::One(FlowData::Tables(Arc::new(TableSelectionData { tables: vec![table_entry()], source_files: vec![] })));
        let config = Json::parse(config).unwrap();
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "s", node_type: "savechanges", text_value: "", input: &input, config: Some(&config), scope: &mut scope };
        save_changes(ctx, &mut call).unwrap()
    }

    #[test]
    fn a_manual_save_writes_whmm_flows_merges_in_context_and_asks_to_open_the_file() {
        let game = std::env::temp_dir().join(format!("whmm-save-test-{}", std::process::id()));
        std::fs::create_dir_all(&game).unwrap();
        let game_text = game.to_string_lossy().to_string();
        let mut ctx = context(&game_text, RunKind::Manual);
        let first = save(&mut ctx, r#"{"packName":"out","flowExecutionId":"x","openInWindows":true}"#);
        assert!(first.success, "{:?}", first.error);
        let result = first.data.unwrap().to_node_data_json();
        let expected = join(&join(&game_text, "whmm_flows"), "out.pack");
        assert_eq!(result.get("savedTo").and_then(Json::as_str), Some(expected.as_str()));
        assert_eq!(result.get("message").and_then(Json::as_str), Some(format!("Successfully saved 1 table(s) to {expected}").as_str()));
        assert_eq!(ctx.opens, vec![OpenRequest { path: expected.clone(), in_viewer: false, in_windows: true }]);
        // The second save to the same path merges with the first through the context, not from the disk.
        let second = save(&mut ctx, r#"{"packName":"out","flowExecutionId":"x"}"#);
        assert!(second.data.unwrap().to_node_data_json().get("message").and_then(Json::as_str).unwrap().starts_with("Successfully saved 2 table(s)"));
        assert_eq!(ctx.opens.len(), 1, "a save that does not ask to open adds nothing");
        // A launch never opens files.
        let mut launch = context(&game_text, RunKind::Launch);
        save(&mut launch, r#"{"packName":"launch_out","flowExecutionId":"x","openInWindows":true}"#);
        assert!(launch.opens.is_empty());
        std::fs::remove_dir_all(&game).unwrap();
    }

    #[test]
    fn input_and_partial_checks() {
        let mut ctx = context("G", RunKind::Manual);
        let input = InputData::Null;
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "s", node_type: "savechanges", text_value: "", input: &input, config: None, scope: &mut scope };
        let result = save_changes(&mut ctx, &mut call).unwrap();
        assert_eq!(result.error.as_deref(), Some("Invalid input: Expected ChangedColumnSelection, TableSelection, or Text data"));
        let partial = Arc::new(TableSelectionData {
            tables: vec![{
                let entry = table_entry();
                let mut table = entry.table.with_rows(entry.table.rows.clone());
                table.read_only = true;
                table.parse_error = Some("cut off".into());
                Arc::new(TableEntry { table: Arc::new(table), name: entry.name.clone(), file_name: entry.file_name.clone(), source_name: "m.pack".into(), source_path: "M\\m.pack".into(), adjusted: None, output: None })
            }],
            source_files: vec![],
        });
        let input = InputData::One(FlowData::Tables(partial));
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "s", node_type: "savechanges", text_value: "", input: &input, config: None, scope: &mut scope };
        let result = save_changes(&mut ctx, &mut call).unwrap();
        assert!(result.partial_save_refusal);
        assert_eq!(result.error.as_deref(), Some("Cannot save partial table 'db\\units_tables\\data__' from M\\m.pack: cut off"));
    }

    fn raw_entry(name: &str, replaces: Option<&str>) -> Arc<TableEntry> {
        let bytes = Arc::new(vec![1u8, 2, 3]);
        let mut table = table_entry().table.with_rows(None);
        table.raw = Some(bytes);
        table.hand_built = true;
        Arc::new(TableEntry {
            name: name.into(),
            file_name: name.into(),
            source_name: "m.pack".into(),
            source_path: "M\\m.pack".into(),
            adjusted: None,
            output: Some(crate::tables::EntryOutput { file_name: Some(name.into()), replaces_source_pack_path: replaces.map(str::to_string), ..Default::default() }),
            table: Arc::new(table),
        })
    }

    fn save_entries(ctx: &mut FlowContext, entries: Vec<Arc<TableEntry>>, config: &str) -> NodeResult<FlowData> {
        let input = InputData::One(FlowData::Tables(Arc::new(TableSelectionData { tables: entries, source_files: vec![] })));
        let config = Json::parse(config).unwrap();
        let mut scope = TaintScope::new(InputTaint::default());
        let mut call = NodeCall { node_id: "s", node_type: "savechanges", text_value: "", input: &input, config: Some(&config), scope: &mut scope };
        save_changes(ctx, &mut call).unwrap()
    }

    #[test]
    fn a_replacement_is_named_after_the_replaced_pack_and_says_so() {
        let game = std::env::temp_dir().join(format!("whmm-replace-test-{}", std::process::id()));
        std::fs::create_dir_all(&game).unwrap();
        let game_text = game.to_string_lossy().to_string();
        let mut ctx = context(&game_text, RunKind::Manual);
        // One replaced pack: its name wins over the configured one; no flow id: data folder and the manual-load hint.
        let one = save_entries(&mut ctx, vec![raw_entry("a\\x.lua", Some(if cfg!(windows) { "D:\\mods\\Orig.PACK" } else { "/mods/Orig.PACK" })), raw_entry("a\\y.lua", Some("d:/mods/orig.pack"))], r#"{"packName":"ignored"}"#);
        assert!(one.success, "{:?}", one.error);
        let data = one.data.unwrap().to_node_data_json();
        // `Map.set` on the same lower-cased key keeps the later spelling.
        let path = join(&join(&game_text, "data"), "orig.pack");
        assert_eq!(data.get("savedTo").and_then(Json::as_str), Some(path.as_str()));
        assert_eq!(
            data.get("message").and_then(Json::as_str),
            Some(format!("Successfully saved 2 table(s) to {path}. Replaces Orig.PACK, orig.pack - disable the original when loading this pack manually").as_str())
        );
        assert_eq!(data.get("replacedPackPaths").map(Json::to_json_string).as_deref(), Some(if cfg!(windows) { r#"["D:\\mods\\Orig.PACK","d:/mods/orig.pack"]"# } else { r#"["/mods/Orig.PACK","d:/mods/orig.pack"]"# }));
        // Two different replaced packs: the configured name, and a flow execution id drops the hint.
        let two = save_entries(&mut ctx, vec![raw_entry("a.lua", Some(if cfg!(windows) { "C:\\m\\one.pack" } else { "/m/one.pack" })), raw_entry("b.lua", Some(if cfg!(windows) { "C:\\m\\two.pack" } else { "/m/two.pack" }))], r#"{"packName":"both","flowExecutionId":"f"}"#);
        let data = two.data.unwrap().to_node_data_json();
        assert_eq!(data.get("savedTo").and_then(Json::as_str), Some(join(&join(&game_text, "whmm_flows"), "both.pack").as_str()));
        assert!(data.get("message").and_then(Json::as_str).unwrap().ends_with(". Replaces one.pack, two.pack"));
        std::fs::remove_dir_all(&game).unwrap();
    }

    #[test]
    fn a_replacement_never_overwrites_its_own_source_and_a_failed_write_is_noted() {
        let game = std::env::temp_dir().join(format!("whmm-replace-fail-{}", std::process::id()));
        std::fs::create_dir_all(&game).unwrap();
        let game_text = game.to_string_lossy().to_string();
        let mut ctx = context(&game_text, RunKind::Manual);
        let source = join(&join(&game_text, "data"), "orig.pack");
        let refused = save_entries(&mut ctx, vec![raw_entry("a.lua", Some(&source.to_uppercase().replace('\\', "/")))], "{}");
        assert!(!refused.success && !refused.partial_save_refusal && refused.failed_replacement_save.is_none());
        assert!(refused.error.unwrap().starts_with("Cannot write the replacement to "));
        assert!(!game.join("data").exists(), "nothing is created before the refusal");
        // The output path is a folder: the write fails after the save started.
        std::fs::create_dir_all(game.join("whmm_flows").join("orig.pack")).unwrap();
        let failed = save_entries(&mut ctx, vec![raw_entry("a.lua", Some("C:\\m\\orig.pack"))], r#"{"flowExecutionId":"f"}"#);
        assert!(!failed.success);
        assert!(failed.error.unwrap().starts_with("Failed to save pack file: "));
        let noted = failed.failed_replacement_save.unwrap();
        assert_eq!(noted.output_path, join(&join(&game_text, "whmm_flows"), "orig.pack"));
        assert_eq!(noted.replaced_pack_paths, vec!["C:\\m\\orig.pack".to_string()]);
        std::fs::remove_dir_all(&game).unwrap();
    }
}
