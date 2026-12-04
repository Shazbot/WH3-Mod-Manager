//! The graph executor: a port of `executeNodeGraph` (`src/nodeGraphExecutor.ts`, audit rules E1 to E17). It is
//! generic over the node actions, so the rules are tested with stub nodes and the real nodes plug in unchanged.
//!
//! One deliberate difference from TypeScript (accepted difference D-B3): the outgoing edges of a disabled node count
//! as pruned from the start, so a node fed by a disabled node and by a live node runs once the live one is done
//! (`docs/FLOWS.md`). TypeScript never ran it, because the disabled node left no result to wait for.
use std::collections::{HashMap, HashSet};

use crate::config::serialize_node_config_for_execution;
use crate::context::FlowContext;
use crate::json::{Json, JsonObject};
use crate::model::{
    is_native_patch_schema_connection, FlowPayload, InputData, NodeResult, SerializedConnection, SerializedNode,
    NATIVE_PATCH_SCHEMA_HANDLE_PREFIX,
};
use crate::taint::{
    concat_entries, unverified_result, DataTaint, InputTaint, TaintScope,
};

/// What a node action receives (`NodeExecutionRequestWithTaint`).
pub struct NodeCall<'a, P> {
    pub node_id: &'a str,
    pub node_type: &'a str,
    pub text_value: &'a str,
    pub input: &'a InputData<P>,
    /// `nodeConfigs[node.id]`; `None` is `undefined`.
    pub config: Option<&'a Json>,
    /// The taint scope of this node: record reads, narrow the output, check sinks.
    pub scope: &'a mut TaintScope,
}

/// The node bodies. `Err` is a throw that no node body catches itself (the executor turns it into a failed result
/// without a taint record, as the `catch` of the TypeScript loop does); node failures are `Ok(NodeResult::failure(..))`.
pub trait NodeActions<P: FlowPayload> {
    /// Names of nodes the engine cannot run in the graph they are in, although their type is covered (a Save Changes
    /// that a Text or ChangedColumnSelection reaches). Reported with the uncovered node types.
    fn refused_by_context(&self, _runs: &[crate::request::RunRequest]) -> Vec<String> {
        Vec::new()
    }

    fn execute(&mut self, ctx: &mut FlowContext, call: NodeCall<'_, P>) -> Result<NodeResult<P>, String>;

    /// `readNativePatchFlowTableSchema(tableName, sourceConfig, sourceText, ctx)`: the declared schema one output
    /// handle of a Native Patch node offers.
    fn read_schema_output(
        &mut self,
        ctx: &mut FlowContext,
        table_name: &str,
        source_config: Option<&Json>,
        source_text: &str,
    ) -> Result<P, String>;
}

/// The request of one graph run (`NodeGraphExecutionRequest`; the context is passed separately).
pub struct GraphRun<'a> {
    pub nodes: &'a [SerializedNode],
    pub connections: &'a [SerializedConnection],
    pub node_configs: Option<&'a JsonObject>,
    pub reset_counters: bool,
}

/// `NodeGraphExecutionResult`. `results` is the `executionResults` Map in insertion (execution) order.
#[derive(Clone, Debug)]
pub struct GraphResult<P> {
    pub success: bool,
    pub results: Vec<(String, NodeResult<P>)>,
    pub total_executed: usize,
    pub success_count: usize,
    pub failure_count: usize,
    /// Disabled nodes and nodes pruned by a control-flow node, in insertion order.
    pub skipped_node_ids: Vec<String>,
    /// Only the graph-level failure ("No starting nodes found in the graph").
    pub error: Option<String>,
}

/// The run was cancelled between two nodes.
#[derive(Debug, PartialEq, Eq)]
pub struct Cancelled;

fn is_multi_output_node_type(node_type: Option<&str>) -> bool {
    matches!(node_type, Some("generaterows" | "generaterowsschema" | "multifilter"))
}

/// An insertion-ordered set of node ids.
#[derive(Default)]
struct OrderedIds {
    order: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedIds {
    fn insert(&mut self, id: &str) {
        if self.seen.insert(id.to_string()) {
            self.order.push(id.to_string());
        }
    }
    fn contains(&self, id: &str) -> bool {
        self.seen.contains(id)
    }
}

/// The `executionResults` Map: `set` on an existing key keeps its position.
struct Results<P> {
    entries: Vec<(String, NodeResult<P>)>,
    index: HashMap<String, usize>,
}

impl<P> Results<P> {
    fn get(&self, id: &str) -> Option<&NodeResult<P>> {
        self.index.get(id).map(|position| &self.entries[*position].1)
    }
    fn set(&mut self, id: &str, result: NodeResult<P>) {
        match self.index.get(id) {
            Some(position) => self.entries[*position].1 = result,
            None => {
                self.index.insert(id.to_string(), self.entries.len());
                self.entries.push((id.to_string(), result));
            }
        }
    }
}

type SchemaOutputs<P> = HashMap<String, P>;

fn schema_output_key(connection: &SerializedConnection) -> String {
    format!("{}\0{}", connection.source_id, connection.source_handle.as_deref().unwrap_or("undefined"))
}

/// Read-only view of the graph while it runs.
struct View<'a, P> {
    node_map: &'a HashMap<&'a str, &'a SerializedNode>,
    results: &'a Results<P>,
    schema_outputs: &'a SchemaOutputs<P>,
}

impl<'a, P: FlowPayload> View<'a, P> {
    fn is_schema_connection(&self, connection: &SerializedConnection) -> bool {
        is_native_patch_schema_connection(
            self.node_map.get(connection.source_id.as_str()).copied(),
            connection.source_handle.as_deref(),
        )
    }

    /// The `(data, uses a multi-output handle)` split shared by data and taint extraction.
    fn multi_output_handle<'c>(&self, connection: &'c SerializedConnection, source: &NodeResult<P>) -> Option<&'c str> {
        let handle = connection.source_handle.as_deref().filter(|handle| !handle.is_empty())?;
        let source_type = self.node_map.get(connection.source_id.as_str()).map(|node| node.node_type.as_str());
        if !is_multi_output_node_type(source_type) {
            return None;
        }
        source.data.as_ref().and_then(|data| data.handle_output(handle)).map(|_| handle)
    }

    /// `extractConnectionData`.
    fn extract_data(&self, connection: &SerializedConnection) -> Option<P> {
        if self.is_schema_connection(connection) {
            return self.schema_outputs.get(&schema_output_key(connection)).cloned();
        }
        let source = self.results.get(&connection.source_id)?;
        if connection.source_handle.as_deref() == Some("else") && source.else_data.as_ref().is_some_and(P::is_truthy) {
            return source.else_data.clone();
        }
        if let Some(handle) = self.multi_output_handle(connection, source) {
            return source.data.as_ref().and_then(|data| data.handle_output(handle)).flatten();
        }
        source.data.clone()
    }

    /// `extractConnectionTaint`: the taint of the payload `extract_data` returns for this edge.
    fn extract_taint(&self, connection: &SerializedConnection) -> DataTaint {
        // Template schemas are declarations built from the template alone.
        if self.is_schema_connection(connection) {
            return DataTaint::clean();
        }
        let Some(source) = self.results.get(&connection.source_id) else { return DataTaint::clean() };
        let result_taint = source.taint.clone().unwrap_or_else(unverified_result);
        if connection.source_handle.as_deref() == Some("else") && source.else_data.as_ref().is_some_and(P::is_truthy) {
            return result_taint.else_data.unwrap_or(result_taint.data);
        }
        if let Some(handle) = self.multi_output_handle(connection, source) {
            return result_taint.by_handle_get(handle).cloned().unwrap_or(result_taint.data);
        }
        result_taint.data
    }

    /// `mergeTableSelectionInputs`.
    fn merge_table_selection_inputs(&self, connections: &[&SerializedConnection]) -> Option<P> {
        let mut source_files: Vec<(Option<String>, P)> = Vec::new();
        let mut all_tables: Vec<P> = Vec::new();
        for connection in connections {
            let Some(parts) = self.extract_data(connection).and_then(|data| data.table_selection_parts()) else { continue };
            all_tables.extend(parts.tables);
            for (path, file) in parts.source_files {
                if !source_files.iter().any(|(existing, _)| *existing == path) {
                    source_files.push((path, file));
                }
            }
        }
        if all_tables.is_empty() {
            return None;
        }
        Some(P::build_table_selection(all_tables, source_files.into_iter().map(|(_, file)| file).collect()))
    }

    /// `buildInputDataForTarget`. `Err` is a throw (a Native Patch socket wired twice).
    fn build_input_data(&self, target: &SerializedNode, incoming: &[&SerializedConnection]) -> Result<InputData<P>, String> {
        let node_type = target.node_type.as_str();
        if matches!(node_type, "mergechanges" | "numericadjustment" | "mathmax" | "mathceil") {
            let present: Vec<Option<P>> =
                incoming.iter().map(|connection| self.extract_data(connection)).filter(Option::is_some).collect();
            return Ok(if present.is_empty() { InputData::Null } else { InputData::List(present) });
        }
        if node_type == "savechanges" {
            let mut all_tables: Vec<P> = Vec::new();
            let mut all_source_files: Vec<P> = Vec::new();
            let mut changed: Vec<P> = Vec::new();
            let mut saw_table_selection = false;
            let mut text: Option<P> = None;
            for connection in incoming {
                let Some(data) = self.extract_data(connection) else { continue };
                match data.type_tag() {
                    Some("Text") if text.is_none() => text = Some(data),
                    Some("TableSelection") => {
                        saw_table_selection = true;
                        if let Some(parts) = data.table_selection_parts() {
                            all_tables.extend(parts.tables);
                            all_source_files.extend(parts.source_files.into_iter().map(|(_, file)| file));
                        }
                    }
                    Some("ChangedColumnSelection") => changed.push(data),
                    _ => {}
                }
            }
            if let Some(text) = text {
                return Ok(InputData::One(text));
            }
            if changed.len() == 1 {
                return Ok(InputData::One(changed.remove(0)));
            }
            if changed.len() > 1 {
                return Ok(InputData::List(changed.into_iter().map(Some).collect()));
            }
            // An empty selection is meaningful: an upstream edit may have deliberately skipped every file because its
            // guard text was already present. Preserve the selection so Save Changes can treat that outcome as a
            // successful no-op instead of receiving null and reporting invalid input.
            if saw_table_selection {
                return Ok(InputData::One(P::build_table_selection(all_tables, all_source_files)));
            }
            return Ok(InputData::Null);
        }
        if node_type == "lookup" {
            let source = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-source"));
            let index = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-index"));
            return Ok(match (source, index) {
                (Some(source), Some(index)) => InputData::List(vec![self.extract_data(source), self.extract_data(index)]),
                _ => InputData::Null,
            });
        }
        if node_type == "readtsvfrompack" {
            let schema = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-schema"));
            let packs = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-packs"));
            return Ok(match schema {
                None => InputData::Null,
                Some(schema) => InputData::List(vec![self.extract_data(schema), packs.and_then(|packs| self.extract_data(packs))]),
            });
        }
        if node_type == "nativepatch" {
            let mut tables: Vec<(String, Option<P>)> = Vec::new();
            for connection in incoming {
                let handle = connection.target_handle.as_deref().unwrap_or("");
                let Some(table) = handle.strip_prefix("input-table:") else { continue };
                if tables.iter().any(|(existing, _)| existing == table) {
                    return Err(format!("Native Patch input socket '{handle}' has more than one incoming connection"));
                }
                tables.push((table.to_string(), self.extract_data(connection)));
            }
            return Ok(InputData::NativePatchInputs(tables));
        }
        if matches!(node_type, "generaterows" | "generaterowsschema" | "dumptotsv" | "combinesametables") && incoming.len() > 1 {
            return Ok(self.merge_table_selection_inputs(incoming).map_or(InputData::Null, InputData::One));
        }
        Ok(match incoming.last() {
            None => InputData::Null,
            Some(last) => self.extract_data(last).map_or(InputData::Null, InputData::One),
        })
    }

    /// `buildInputTaintForTarget`: the same edges, in the same order, with the same filtering, so the taint is aligned
    /// with the input the node receives.
    fn build_input_taint(&self, target: &SerializedNode, incoming: &[&SerializedConnection]) -> InputTaint {
        let node_type = target.node_type.as_str();
        if matches!(node_type, "mergechanges" | "numericadjustment" | "mathmax" | "mathceil") {
            let present: Vec<&&SerializedConnection> =
                incoming.iter().filter(|connection| self.extract_data(connection).is_some()).collect();
            return InputTaint::list(present.into_iter().map(|connection| self.extract_taint(connection)).collect());
        }
        if node_type == "savechanges" {
            let mut table_parts: Vec<(DataTaint, usize)> = Vec::new();
            let mut changed: Vec<DataTaint> = Vec::new();
            let mut text: Option<DataTaint> = None;
            for connection in incoming {
                let Some(data) = self.extract_data(connection) else { continue };
                match data.type_tag() {
                    Some("Text") if text.is_none() => text = Some(self.extract_taint(connection)),
                    Some("TableSelection") => {
                        let count = data.table_selection_parts().map_or(0, |parts| parts.tables.len());
                        table_parts.push((self.extract_taint(connection), count));
                    }
                    Some("ChangedColumnSelection") => changed.push(self.extract_taint(connection)),
                    _ => {}
                }
            }
            if let Some(text) = text {
                return InputTaint::single(text);
            }
            if changed.len() == 1 {
                return InputTaint::single(changed.remove(0));
            }
            if changed.len() > 1 {
                return InputTaint::list(changed);
            }
            if !table_parts.is_empty() {
                return InputTaint::single(concat_entries(&table_parts));
            }
            return InputTaint::single(DataTaint::clean());
        }
        if node_type == "lookup" {
            let source = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-source"));
            let index = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-index"));
            return match (source, index) {
                (Some(source), Some(index)) => InputTaint::list(vec![self.extract_taint(source), self.extract_taint(index)]),
                _ => InputTaint::single(DataTaint::clean()),
            };
        }
        if node_type == "readtsvfrompack" {
            let schema = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-schema"));
            let packs = incoming.iter().find(|connection| connection.target_handle.as_deref() == Some("input-packs"));
            return match schema {
                None => InputTaint::single(DataTaint::clean()),
                Some(schema) => {
                    let mut list = vec![self.extract_taint(schema)];
                    if let Some(packs) = packs {
                        list.push(self.extract_taint(packs));
                    }
                    InputTaint::list(list)
                }
            };
        }
        if node_type == "nativepatch" {
            let mut handles: Vec<(String, DataTaint)> = Vec::new();
            for connection in incoming {
                let handle = connection.target_handle.as_deref().unwrap_or("");
                let Some(table) = handle.strip_prefix("input-table:") else { continue };
                let taint = self.extract_taint(connection);
                match handles.iter_mut().find(|(existing, _)| existing == table) {
                    Some(slot) => slot.1 = taint,
                    None => handles.push((table.to_string(), taint)),
                }
            }
            return InputTaint { handles: Some(handles), ..InputTaint::default() };
        }
        if matches!(node_type, "generaterows" | "generaterowsschema" | "dumptotsv" | "combinesametables") && incoming.len() > 1 {
            let mut parts: Vec<(DataTaint, usize)> = Vec::new();
            for connection in incoming {
                let Some(data) = self.extract_data(connection) else { continue };
                let Some(selection) = data.table_selection_parts() else { continue };
                parts.push((self.extract_taint(connection), selection.tables.len()));
            }
            return InputTaint::single(concat_entries(&parts));
        }
        match incoming.last() {
            None => InputTaint::single(DataTaint::clean()),
            Some(last) => InputTaint::single(self.extract_taint(last)),
        }
    }
}

/// The text a node action gets as `textValue`: the serialized config when the request carries none, the string itself
/// for a string config, else `""`.
fn text_value_of(node: &SerializedNode, config: Option<&Json>) -> String {
    match config {
        None => serialize_node_config_for_execution(node),
        Some(Json::Str(text)) => text.clone(),
        Some(_) => String::new(),
    }
}

/// `executeNodeGraph`. `Err(Cancelled)` when `cancelled` turned true between two nodes.
pub fn execute_graph<P: FlowPayload, A: NodeActions<P>>(
    run: &GraphRun<'_>,
    ctx: &mut FlowContext,
    actions: &mut A,
    cancelled: &dyn Fn() -> bool,
) -> Result<GraphResult<P>, Cancelled> {
    // E1: a manual run resets the counters; a launch passes `false` after the first flow.
    if run.reset_counters {
        ctx.counters.reset();
    }
    let node_map: HashMap<&str, &SerializedNode> = run.nodes.iter().map(|node| (node.id.as_str(), node)).collect();
    let mut outgoing_by_source: HashMap<&str, Vec<&SerializedConnection>> = HashMap::new();
    let mut incoming_by_target: HashMap<&str, Vec<&SerializedConnection>> = HashMap::new();
    let mut incoming_edges: HashSet<&str> = HashSet::new();
    let is_schema = |connection: &SerializedConnection| {
        is_native_patch_schema_connection(
            node_map.get(connection.source_id.as_str()).copied(),
            connection.source_handle.as_deref(),
        )
    };
    // E3: Native Patch schema connections are declarations, not runtime dependencies.
    let schema_connections: Vec<&SerializedConnection> = run.connections.iter().filter(|c| is_schema(c)).collect();
    let schema_connection_keys: HashSet<String> = schema_connections.iter().map(|c| c.key()).collect();
    for connection in run.connections {
        if schema_connection_keys.contains(&connection.key()) {
            continue;
        }
        outgoing_by_source.entry(connection.source_id.as_str()).or_default().push(connection);
        incoming_by_target.entry(connection.target_id.as_str()).or_default().push(connection);
        incoming_edges.insert(connection.target_id.as_str());
    }
    // E4: starting nodes are the nodes in array order with no (non-schema) incoming edge.
    let starting_nodes: Vec<&SerializedNode> = run.nodes.iter().filter(|node| !incoming_edges.contains(node.id.as_str())).collect();
    if starting_nodes.is_empty() {
        return Ok(GraphResult {
            success: false,
            results: Vec::new(),
            total_executed: 0,
            success_count: 0,
            failure_count: 0,
            skipped_node_ids: Vec::new(),
            error: Some("No starting nodes found in the graph".into()),
        });
    }

    let mut results: Results<P> = Results { entries: Vec::new(), index: HashMap::new() };
    let mut schema_outputs: SchemaOutputs<P> = HashMap::new();
    let mut executed: HashSet<String> = HashSet::new();
    // Edges pruned by a control-flow node, plus every edge leaving a node they made unreachable.
    let mut dead: HashSet<String> = HashSet::new();
    // Nodes that can never run because every path into them was pruned.
    let mut skipped = OrderedIds::default();
    // D-B3: the edges leaving a disabled node carry nothing, so they count as pruned from the start. A node fed by a
    // disabled node and by a live node then runs as soon as the live one is done (`docs/FLOWS.md`); TypeScript never ran
    // it, because the disabled node left no result to wait for. Nothing is skipped because of it: a node whose only way
    // in is such an edge simply never gets queued.
    for node in run.nodes.iter().filter(|node| node.is_disabled()) {
        for connection in outgoing_by_source.get(node.id.as_str()).into_iter().flatten() {
            dead.insert(connection.key());
        }
    }

    // E5: a FIFO of nodes, seeded with the starting nodes; a node is queued once per satisfied incoming edge.
    let mut queue: Vec<&SerializedNode> = starting_nodes;
    let mut position = 0;
    while position < queue.len() {
        if cancelled() {
            return Err(Cancelled);
        }
        let node = queue[position];
        position += 1;
        if executed.contains(&node.id) {
            continue;
        }
        // E7: a disabled node produces no result and is skipped (its edges were pruned up front, see D-B3).
        if node.is_disabled() {
            skipped.insert(&node.id);
            executed.insert(node.id.clone());
            continue;
        }

        // The body of the TypeScript `try`: a throw becomes a failed result for this node (E13).
        let outcome: Result<NodeResult<P>, String> = (|| {
            let config = run.node_configs.and_then(|configs| configs.get(&node.id));
            let text_value = text_value_of(node, config);
            // E9: each schema output is computed once per (source, handle).
            let schema_incoming: Vec<&SerializedConnection> =
                schema_connections.iter().copied().filter(|connection| connection.target_id == node.id).collect();
            for connection in &schema_incoming {
                let key = schema_output_key(connection);
                if schema_outputs.contains_key(&key) {
                    continue;
                }
                let source = node_map[connection.source_id.as_str()];
                let source_config = run.node_configs.and_then(|configs| configs.get(&source.id));
                let source_text = text_value_of(source, source_config);
                let handle = connection.source_handle.as_deref().unwrap_or("");
                let table_name = &handle[NATIVE_PATCH_SCHEMA_HANDLE_PREFIX.len()..];
                let output = actions.read_schema_output(ctx, table_name, source_config, &source_text)?;
                schema_outputs.insert(key, output);
            }
            // E10: the live incoming edges, then the schema edges.
            let mut incoming: Vec<&SerializedConnection> = incoming_by_target
                .get(node.id.as_str())
                .into_iter()
                .flatten()
                .copied()
                .filter(|connection| !dead.contains(&connection.key()))
                .collect();
            incoming.extend(schema_incoming.iter().copied());
            let view = View { node_map: &node_map, results: &results, schema_outputs: &schema_outputs };
            let input = view.build_input_data(node, &incoming)?;
            let input_taint = view.build_input_taint(node, &incoming);
            // E17: every node runs inside a taint scope; its result gets the finalized taint.
            let mut scope = TaintScope::new(input_taint);
            let mut result = actions.execute(
                ctx,
                NodeCall { node_id: &node.id, node_type: &node.node_type, text_value: &text_value, input: &input, config, scope: &mut scope },
            )?;
            result.taint = Some(scope.finalize_result_taint());
            Ok(result)
        })();

        let result = match outcome {
            Ok(result) => result,
            Err(message) => {
                let message = if message.is_empty() { "Unknown error".to_string() } else { message };
                results.set(&node.id, NodeResult::failure(message));
                executed.insert(node.id.clone());
                continue;
            }
        };
        let active_handles = result.active_output_handles.clone();
        let success = result.success;
        results.set(&node.id, result);
        executed.insert(node.id.clone());
        // E6: a failed node never queues its targets.
        if !success {
            continue;
        }
        let outgoing: &[&SerializedConnection] = outgoing_by_source.get(node.id.as_str()).map(Vec::as_slice).unwrap_or(&[]);

        // E12: a control-flow node reports which of its handles the run continues through. Prune the other handles
        // first, so the dependency check below already knows those edges are dead.
        if let Some(active) = &active_handles {
            for connection in outgoing {
                if active.iter().any(|handle| handle == connection.source_handle.as_deref().unwrap_or("")) {
                    continue;
                }
                mark_connection_dead(connection, &incoming_by_target, &outgoing_by_source, &executed, &mut dead, &mut skipped);
            }
        }

        for connection in outgoing {
            if dead.contains(&connection.key()) {
                continue;
            }
            let Some(target) = node_map.get(connection.target_id.as_str()).copied() else { continue };
            if executed.contains(&target.id) || skipped.contains(&target.id) {
                continue;
            }
            // E6: a dependency is satisfied when it succeeded, or when its edge was pruned and carries nothing.
            let all_dependencies_completed = incoming_by_target.get(target.id.as_str()).into_iter().flatten().all(|incoming| {
                dead.contains(&incoming.key())
                    || (executed.contains(&incoming.source_id) && results.get(&incoming.source_id).is_some_and(|result| result.success))
            });
            if all_dependencies_completed {
                queue.push(target);
            }
        }
    }

    // E14/E15.
    let success_count = results.entries.iter().filter(|(_, result)| result.success).count();
    let failure_count = results.entries.len() - success_count;
    Ok(GraphResult {
        success: failure_count == 0,
        total_executed: results.entries.len(),
        success_count,
        failure_count,
        skipped_node_ids: skipped.order,
        results: results.entries,
        error: None,
    })
}

/// `markConnectionDead`: marks an edge dead and, when that leaves its target with no live way in, marks the target
/// skipped and kills its own outgoing edges too. That is what prunes a whole branch. A node fed by both branches
/// keeps a live edge, so it still runs once that edge's source completes.
fn mark_connection_dead(
    connection: &SerializedConnection,
    incoming_by_target: &HashMap<&str, Vec<&SerializedConnection>>,
    outgoing_by_source: &HashMap<&str, Vec<&SerializedConnection>>,
    executed: &HashSet<String>,
    dead: &mut HashSet<String>,
    skipped: &mut OrderedIds,
) {
    if !dead.insert(connection.key()) {
        return;
    }
    let target_id = connection.target_id.as_str();
    if skipped.contains(target_id) || executed.contains(target_id) {
        return;
    }
    let has_live_way_in =
        incoming_by_target.get(target_id).into_iter().flatten().any(|incoming| !dead.contains(&incoming.key()));
    if has_live_way_in {
        return;
    }
    skipped.insert(target_id);
    for outgoing in outgoing_by_source.get(target_id).into_iter().flatten() {
        mark_connection_dead(outgoing, incoming_by_target, outgoing_by_source, executed, dead, skipped);
    }
}
