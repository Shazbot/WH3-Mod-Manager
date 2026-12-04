//! The flow engine: a port of the graph executor and the node actions of `src/nodeGraphExecutor.ts` and
//! `src/nodeExecutor.ts` (S7). Pure Rust, no napi; `whmm-backend` exposes it as the `flows_*` commands.
#![forbid(unsafe_code)]

pub mod config;
pub mod context;
pub mod determinism;
pub mod executor;
pub mod js_coerce;
pub mod json;
pub mod model;
pub mod nodes;
pub mod paths;
pub mod prepare;
pub mod request;
pub mod taint;

#[cfg(test)]
mod executor_tests;

use crate::context::FlowContext;
use crate::executor::{NodeActions, NodeCall};
use crate::json::Json;
use crate::model::NodeResult;

/// The node types this engine runs. A graph with any other type is refused (`UNSUPPORTED_NODE_TYPES`) and the caller
/// runs it on the TypeScript engine. Keep `RUST_FLOW_NODE_TYPES` in `src/utility/flowsNative.ts` equal to this list
/// (a test compares them through `flows_covered_node_types`).
pub const COVERED_NODE_TYPES: &[&str] = &["packedfiles", "packfilesdropdown", "removepacksource", "allenabledmods", "conditionalbranch"];

/// The real node actions (S7-1 step 2: the pack source nodes and the conditional branch).
#[derive(Debug, Default)]
pub struct EngineNodes;

impl NodeActions<Json> for EngineNodes {
    fn execute(&mut self, ctx: &mut FlowContext, mut call: NodeCall<'_, Json>) -> Result<NodeResult<Json>, String> {
        use crate::nodes::sources;
        Ok(match call.node_type {
            "packedfiles" => sources::packed_files(ctx, call.text_value),
            "packfilesdropdown" => sources::pack_files_dropdown(ctx, call.text_value, call.config),
            "removepacksource" => sources::remove_pack_source(call.text_value, call.config, call.input),
            "allenabledmods" => sources::all_enabled_mods(ctx, call.text_value, call.config),
            "conditionalbranch" => sources::conditional_branch(&mut call),
            other => return Err(format!("Node type '{other}' is not implemented by the Rust flow engine")),
        })
    }

    fn read_schema_output(
        &mut self,
        _ctx: &mut FlowContext,
        table_name: &str,
        _source_config: Option<&Json>,
        _source_text: &str,
    ) -> Result<Json, String> {
        Err(format!("Native Patch schema '{table_name}' is not implemented by the Rust flow engine"))
    }
}
