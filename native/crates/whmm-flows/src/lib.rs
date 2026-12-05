//! The flow engine: a port of the graph executor and the node actions of `src/nodeGraphExecutor.ts` and
//! `src/nodeExecutor.ts` (S7). Pure Rust, no napi; `whmm-backend` exposes it as the `flows_*` commands.
#![forbid(unsafe_code)]

pub mod onnx_runtime;
pub mod changed;
pub mod config;
pub mod context;
pub mod data;
pub mod determinism;
pub mod executor;
pub mod formula;
pub mod js_coerce;
pub use whmm_core::json;
pub mod launch;
mod launch_cache;
pub mod model;
pub mod nodes;
pub mod output;
pub mod paths;
pub mod prepare;
pub mod request;
pub mod tables;
pub mod taint;
pub mod type_to_buffer;

#[cfg(test)]
mod executor_tests;

use crate::context::FlowContext;
use crate::executor::{NodeActions, NodeCall};
use crate::data::FlowData;
use crate::json::Json;
use crate::model::NodeResult;

/// The node types this engine runs. A manual graph with any other type is refused (`UNSUPPORTED_NODE_TYPES`) before
/// anything runs; there is no fallback to the TypeScript engine. Keep `RUST_FLOW_NODE_TYPES` in
/// `test/helpers/flowParity/coveredNodeTypes.ts` equal to this list (a test compares them through
/// `flows_covered_node_types`).
pub const COVERED_NODE_TYPES: &[&str] = &[
    "packedfiles",
    "packfilesdropdown",
    "removepacksource",
    "allenabledmods",
    "conditionalbranch",
    "tableselection",
    "tableselectiondropdown",
    "columnselection",
    "columnselectiondropdown",
    "groupbycolumns",
    "textsurround",
    "appendtext",
    "textjoin",
    "groupedcolumnstotext",
    "removetables",
    "filter",
    "multifilter",
    "deduplicate",
    "numericadjustment",
    "mathmax",
    "mathceil",
    "mergechanges",
    "indextable",
    "lookup",
    "flattennested",
    "extracttable",
    "aggregatenested",
    "groupby",
    "combinesametables",
    "savechanges",
    "dumptotsv",
    "customschema",
    "customrowsinput",
    "readtsvfrompack",
    "editloctext",
    "generaterows",
    "generaterowsschema",
    "addnewcolumn",
    "getcountercolumn",
    "referencelookup",
    "reversereferencelookup",
    "packfileoperations",
    "deepclone",
    "nativepatch",
    "editxmlfile",
    "edittextfile",
    "onnx",
];

/// The real node actions (S7-1 step 2: the pack source nodes and the conditional branch).
#[derive(Debug, Default)]
pub struct EngineNodes;

fn lift(result: NodeResult<Json>) -> NodeResult<FlowData> {
    NodeResult {
        success: result.success,
        data: result.data.map(FlowData::Json),
        else_data: result.else_data.map(FlowData::Json),
        multi_outputs: result.multi_outputs.map(|outputs| outputs.into_iter().map(|(key, value)| (key, FlowData::Json(value))).collect()),
        active_output_handles: result.active_output_handles,
        error: result.error,
        warnings: result.warnings,
        taint: result.taint,
        partial_save_refusal: result.partial_save_refusal,
        failed_replacement_save: result.failed_replacement_save,
    }
}

impl NodeActions<FlowData> for EngineNodes {

    fn execute(&mut self, ctx: &mut FlowContext, mut call: NodeCall<'_, FlowData>) -> Result<NodeResult<FlowData>, String> {
        use crate::nodes::{onnx, textedit, xmledit, custom, deepclone, filters, generate, nativepatch, numeric, packops, reference, sources, tableops, tables, text, writers};
        // A node body that throws is caught by `executeNode`: the node fails with the message (and keeps its taint).
        let throwing = |outcome: Result<NodeResult<FlowData>, String>| outcome.unwrap_or_else(NodeResult::failure);
        Ok(match call.node_type {
            "packedfiles" => lift(sources::packed_files(ctx, call.text_value)),
            "packfilesdropdown" => lift(sources::pack_files_dropdown(ctx, call.text_value, call.config)),
            "removepacksource" => lift(sources::remove_pack_source(call.text_value, call.config, call.input)),
            "allenabledmods" => lift(sources::all_enabled_mods(ctx, call.text_value, call.config)),
            "conditionalbranch" => sources::conditional_branch(&mut call),
            "tableselection" => tables::table_selection_node(ctx, &mut call),
            "tableselectiondropdown" => tables::table_selection_dropdown_node(ctx, &mut call),
            "columnselection" => tables::column_selection_node(&mut call),
            "columnselectiondropdown" => tables::column_selection_dropdown_node(&mut call),
            "groupbycolumns" => tables::group_by_columns_node(&mut call),
            "textsurround" => text::text_surround(&call),
            "appendtext" => text::append_text(&call),
            "textjoin" => text::text_join(&call),
            "groupedcolumnstotext" => text::grouped_columns_to_text(&call),
            "removetables" => text::remove_tables(&mut call),
            "filter" => filters::filter(&mut call),
            "multifilter" => filters::multi_filter(&mut call),
            "deduplicate" => filters::deduplicate(ctx, &mut call),
            "numericadjustment" => numeric::numeric_adjustment(&mut call),
            "mathmax" => numeric::math_max(&mut call),
            "mathceil" => numeric::math_ceil(&mut call),
            "mergechanges" => numeric::merge_changes(&mut call),
            "indextable" => throwing(tableops::index_table(&mut call)),
            "lookup" => throwing(tableops::lookup(&mut call)),
            "flattennested" => throwing(tableops::flatten_nested(&mut call)),
            "extracttable" => throwing(tableops::extract_table(&mut call)),
            "aggregatenested" => throwing(tableops::aggregate_nested(&mut call)),
            "groupby" => throwing(tableops::group_by(&mut call)),
            "combinesametables" => throwing(tableops::combine_same_tables(&mut call)),
            "savechanges" => throwing(writers::save_changes(ctx, &mut call)),
            "dumptotsv" => throwing(writers::dump_to_tsv(ctx, &mut call)),
            "customschema" => custom::custom_schema(&call),
            "customrowsinput" => throwing(custom::custom_rows_input(&call)),
            "readtsvfrompack" => throwing(custom::read_tsv_from_pack(ctx, &call)),
            "editloctext" => throwing(custom::edit_loc_text(&mut call)),
            "generaterows" | "generaterowsschema" => throwing(generate::generate_rows(ctx, &mut call)),
            "addnewcolumn" => throwing(generate::add_new_column(&mut call)),
            "referencelookup" => reference::reference_lookup(ctx, &mut call),
            "reversereferencelookup" => reference::reverse_reference_lookup(ctx, &mut call),
            "editxmlfile" => throwing(xmledit::edit_xml_file(ctx, &mut call)),
            "edittextfile" => throwing(textedit::edit_text_file(ctx, &mut call)),
            "onnx" => throwing(onnx::onnx(ctx, &mut call)),
            "nativepatch" => throwing(nativepatch::native_patch(ctx, &mut call)),
            "deepclone" => throwing(deepclone::deep_clone(ctx, &mut call)),
            "packfileoperations" => throwing(packops::pack_file_operations(ctx, &mut call)),
            "getcountercolumn" => throwing(generate::get_counter_column(ctx, &mut call)),
            other => return Err(format!("Node type '{other}' is not implemented by the Rust flow engine")),
        })
    }

    fn read_schema_output(
        &mut self,
        ctx: &mut FlowContext,
        table_name: &str,
        source_config: Option<&Json>,
        source_text: &str,
    ) -> Result<FlowData, String> {
        crate::nodes::nativepatch::read_schema_output(ctx, table_name, source_config, source_text)
    }
}
