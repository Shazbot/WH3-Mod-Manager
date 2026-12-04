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
pub const COVERED_NODE_TYPES: &[&str] = &[];

/// The real node actions. No node is ported yet (S7-1 step 1): the request gate keeps every node type away from here.
#[derive(Debug, Default)]
pub struct EngineNodes;

impl NodeActions<Json> for EngineNodes {
    fn execute(&mut self, _ctx: &mut FlowContext, call: NodeCall<'_, Json>) -> Result<NodeResult<Json>, String> {
        Err(format!("Node type '{}' is not implemented by the Rust flow engine", call.node_type))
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
