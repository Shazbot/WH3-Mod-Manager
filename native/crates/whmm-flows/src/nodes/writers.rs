//! Writer nodes. `savechanges` (`executeSaveChangesNode`, `src/nodeExecutor.ts`) for a TableSelection input.
//!
//! The output location, the file names (random suffix from the injected stream, local time from the injected clock),
//! the merge into an earlier output pack and the pack bytes follow TypeScript: `whmm_flows` when the node carries a
//! `flowExecutionId` and `data` otherwise; the pack is written sorted and uncompressed by `write_pack_sorted`, through
//! a temporary file and a rename (accepted difference D-ATOMIC: the bytes are the same, the way they get there is
//! not). A manual run returns the paths `openSavedFileForManualRun` would open instead of opening them.
//!
//! Text and ChangedColumnSelection inputs are S7-2 step 2; the engine refuses graphs that could feed them
//! (`request::save_changes_needs_step_two`).
use std::sync::Arc;

use whmm_core::pack::PackGame;
use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};

use crate::context::{FlowContext, OpenRequest};
use crate::data::FlowData;
use crate::executor::NodeCall;
use crate::json::{obj, Json};
use crate::model::NodeResult;
use crate::nodes::{config_field, get_node_config};
use crate::output::{merge_output_pack_files, random_suffix, serialize_out_file, OutFile};
use crate::paths::join;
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

/// `executeSaveChangesNode`.
pub fn save_changes(ctx: &mut FlowContext, call: &mut NodeCall<'_, FlowData>) -> Outcome {
    let parsed = get_node_config(call.config, call.text_value).filter(Json::is_truthy);
    let (pack_name, flow_execution_id, open_in_windows, open_in_viewer, save_as_movie) = match &parsed {
        Some(_) => (
            text_field(&parsed, "packName"),
            text_field(&parsed, "flowExecutionId"),
            flag_field(&parsed, "openInWindows"),
            flag_field(&parsed, "openInViewer"),
            flag_field(&parsed, "saveAsMoviePack"),
        ),
        None => (String::new(), String::new(), false, false, false),
    };
    let input = match call.input.one() {
        Some(FlowData::Tables(data)) => Arc::clone(data),
        Some(FlowData::Changed(_)) | Some(FlowData::Json(_)) if call.input.one().is_some_and(|data| matches!(data, FlowData::Changed(_)) || data.as_json().and_then(|json| json.get("type")).and_then(Json::as_str) == Some("Text")) => {
            return Err("Save Changes of a Text or ChangedColumnSelection input is not ported yet (S7-2 step 2)".into());
        }
        _ => {
            if matches!(call.input, crate::model::InputData::List(_)) {
                return Err("Save Changes of several ChangedColumnSelection inputs is not ported yet (S7-2 step 2)".into());
            }
            return Ok(NodeResult::failure("Invalid input: Expected ChangedColumnSelection, TableSelection, or Text data"));
        }
    };

    // Before anything is created or merged.
    let entries: Vec<SinkTableEntry> = input
        .tables
        .iter()
        .map(|table| SinkTableEntry {
            name: Some(table.name.clone()),
            file_name: Some(table.file_name.clone()),
            output_file_name: None,
            raw: false,
            source_pack: Some(table.source_path.clone()),
            packed_file_name: Some(table.table.name.clone()),
        })
        .collect();
    if let Err(refused) = call.scope.clear_table_selection_sink("Save Changes", &entries) {
        return Ok(refusal(refused.message));
    }

    struct Pending {
        table_name: String,
        table: Arc<crate::tables::PackedTable>,
    }
    let mut pending: Vec<Pending> = Vec::new();
    for table in &input.tables {
        if table.table.read_only || table.table.parse_error.is_some() {
            let from = if table.source_path.is_empty() { String::new() } else { format!(" from {}", table.source_path) };
            let reason = table.table.parse_error.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| "table is read-only".to_string());
            return Ok(refusal(format!("Cannot save partial table '{}'{from}: {reason}", table.table.name)));
        }
        if !table.table.has_schema_rows() {
            continue;
        }
        pending.push(Pending { table_name: table.name.clone(), table: Arc::clone(&table.table) });
    }

    // Empty output is a valid outcome for guarded edits.
    if pending.is_empty() {
        if let Err(refused) = call.scope.assert_empty_save_is_not_partial("Save Changes") {
            return Ok(refusal(refused.message));
        }
        return Ok(NodeResult::ok(Some(FlowData::Json(obj([
            ("type", Json::Str("SaveResult".into())),
            ("savedTo", Json::Str(String::new())),
            ("format", Json::Str("pack".into())),
            ("message", Json::Str("No changes to save".into())),
            ("replacedPackPaths", Json::Arr(Vec::new())),
        ])))));
    }

    let pack_base_name = if !pack_name.is_empty() {
        pack_name
    } else if !flow_execution_id.is_empty() {
        format!("node_graph_output_{flow_execution_id}")
    } else {
        let (year, month, day, hour, minute, second, _) = ctx.determinism.clock.local_fields();
        format!("node_graph_output_{year:04}-{month:02}-{day:02}_{hour:02}-{minute:02}-{second:02}")
    };

    // `db\<table>\<pack>_<suffix>`: one `Math.random()` per file, in order.
    let mut to_save: Vec<OutFile> = Vec::new();
    for item in pending {
        let suffix = random_suffix(ctx.determinism.rng.next_f64());
        let table_name = if item.table_name.is_empty() { "unknown_table" } else { item.table_name.strip_prefix("db\\").unwrap_or(&item.table_name) };
        let field_count = item.table.table_schema.as_ref().map_or(0, |schema| schema.parsed.fields.len());
        let version = item.table.version;
        to_save.push(OutFile::Table { name: format!("db\\{table_name}\\{pack_base_name}_{suffix}"), table: item.table, version, field_count });
    }

    let game_path = ctx.env.game_path.clone();
    let output_dir = join(&game_path, if flow_execution_id.is_empty() { "data" } else { "whmm_flows" });
    let pack_file_path = join(&output_dir, &format!("{pack_base_name}.pack"));
    if !std::path::Path::new(&output_dir).exists() {
        std::fs::create_dir_all(&output_dir).map_err(|error| error.to_string())?;
    }

    let attempt = (|| -> Result<usize, String> {
        let files = merge_output_pack_files(ctx, &pack_file_path, to_save)?;
        let mut entries: Vec<PackWriteEntry> = Vec::with_capacity(files.len());
        for file in &files {
            entries.push(PackWriteEntry::buffer(file.name(), serialize_out_file(file)?, false));
        }
        let game = PackGame::from_id(&ctx.env.app_data.current_game).ok_or_else(|| "Unknown game".to_string())?;
        write_pack_sorted(&pack_file_path, game, entries, &[], if save_as_movie { PackType::Movie } else { PackType::Mod })
            .map_err(|error| error.0)?;
        Ok(files.len())
    })();
    match attempt {
        Ok(count) => {
            if ctx.is_manual_run && (open_in_viewer || open_in_windows) {
                ctx.opens.push(OpenRequest { path: pack_file_path.clone(), in_viewer: open_in_viewer, in_windows: open_in_windows });
            }
            Ok(NodeResult::ok(Some(FlowData::Json(obj([
                ("type", Json::Str("SaveResult".into())),
                ("savedTo", Json::Str(pack_file_path.clone())),
                ("format", Json::Str("pack".into())),
                ("message", Json::Str(format!("Successfully saved {count} table(s) to {pack_file_path}"))),
                ("replacedPackPaths", Json::Arr(Vec::new())),
            ])))))
        }
        Err(message) => Ok(NodeResult::failure(format!("Failed to save pack file: {message}"))),
    }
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
                payload: None,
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
            vanilla_db_cache_path: None,
            vanilla_pack_index_path: None,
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
                Arc::new(TableEntry { table: Arc::new(table), name: entry.name.clone(), file_name: entry.file_name.clone(), source_name: "m.pack".into(), source_path: "M\\m.pack".into(), adjusted: None })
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
}
