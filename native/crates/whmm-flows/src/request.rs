//! The request and response of `flows_execute_graph`: the contract of the S7-0 harness (`RustExecuteGraphRequest` and
//! `RustExecuteGraphResponse` in `test/helpers/flowParity/types.ts`), run on the executor.
use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::js::cmp_utf16;

use crate::context::{AppData, FlowContext, FlowEnvironment, ModRef, RunKind, VanillaPackIndexArg};
use crate::determinism::{Determinism, DeterminismSpec};
use crate::executor::{execute_graph, Cancelled, GraphRun, NodeActions};
use crate::json::{Json, JsonObject};
use crate::model::{FlowPayload, NodeResult, SerializedConnection, SerializedNode};
use crate::prepare::{prepare_flow, FlowData};
use crate::taint::ResultTaint;

/// `error.code` of the command when a graph uses a node type this engine does not run yet.
pub const UNSUPPORTED_NODE_TYPES: &str = "UNSUPPORTED_NODE_TYPES";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareRequest {
    pub pack_name: String,
    pub options: Vec<Json>,
    #[serde(default)]
    pub option_values: Option<JsonObject>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub nodes: Vec<SerializedNode>,
    pub connections: Vec<SerializedConnection>,
    #[serde(default)]
    pub node_configs: Option<JsonObject>,
    /// Default true: a manual run resets the counters.
    #[serde(default = "default_true")]
    pub reset_counters: bool,
    /// New per-mod context for this run (the first run always starts with a new one).
    #[serde(default)]
    pub fresh_context: bool,
    /// Raw flow: prepared here (a port of `prepareFlow`) before it runs; the prepared graph is returned.
    #[serde(default)]
    pub prepare: Option<PrepareRequest>,
    #[serde(default)]
    pub flow_file_name: Option<String>,
    #[serde(default)]
    pub flow_source_pack_path: Option<String>,
    #[serde(default)]
    pub flow_source_pack_name: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteGraphRequest {
    pub context: RunKind,
    pub game_path: String,
    pub data_folder: String,
    pub mods_folder: String,
    pub app_data: AppData,
    /// `DBNameToDBVersions[appData.currentGame]`.
    #[serde(default)]
    pub schemas: Json,
    /// `getDefaultTableVersions()`: table name to its default version (Generate Rows picks the schema version with it).
    #[serde(default)]
    pub default_table_versions: Json,
    /// `sortByNameAndLoadOrder(appData.enabledMods)` as paths, lowest priority first (Pack File Operations ranks packs
    /// with it); absent: the order of `appData.enabledMods`.
    #[serde(default)]
    pub mod_load_order: Option<Vec<String>>,
    /// The packs a selected Native Patch template pack is looked up in (see `FlowEnvironment::native_patch_packs`).
    #[serde(default)]
    pub native_patch_packs: Vec<ModRef>,
    /// Deep Clone's reference data (see `FlowEnvironment::deep_clone_references`).
    #[serde(default)]
    pub deep_clone_references: Json,
    /// The pinned clock and random stream (tests); the real clock and a clock-seeded stream when absent.
    #[serde(default)]
    pub deterministic: Option<DeterminismSpec>,
    pub runs: Vec<RunRequest>,
    /// The vanilla DB cache file TS ensured; `None`: no cache, tables are read from the packs.
    #[serde(default)]
    pub vanilla_db_cache_path: Option<String>,
    /// TS's confirmed index plus its expected identity; absent or null path falls back to actual vanilla pack files.
    #[serde(default)]
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// See `FlowEnvironment::onnx_runtime_path`.
    #[serde(default)]
    pub onnx_runtime_path: Option<String>,
    /// `-new Date(now).getTimezoneOffset()` of the run's "now" (the adapter computes it for real runs, the harness from
    /// its pinned clock and zone). Local-time formatting uses this fixed offset.
    #[serde(default)]
    pub utc_offset_minutes: f64,
    /// Test only: every node's `data`, `elseData`, `multiOutputs` and `activeOutputHandles` come back too.
    #[serde(default)]
    pub include_node_data: bool,
    /// Test only: with `includeNodeData`, the nodes whose data comes back (all of them when absent). A real corpus flow
    /// holds more table data than one response string can carry, so the harness asks for a few nodes at a time.
    #[serde(default)]
    pub node_data_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeReport {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warnings: Option<Vec<String>>,
    /// The node's `ResultTaint`; a result without one counts as unverified.
    pub taint: ResultTaint,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub partial_save_refusal: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_replacement_save: Option<crate::model::FailedReplacementSave>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub else_data: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub multi_outputs: Option<JsonObject>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_output_handles: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedOut {
    pub nodes: Vec<SerializedNode>,
    pub connections: Vec<SerializedConnection>,
    pub node_configs: JsonObject,
}

/// `FlowRunResult`: the slim manual-run result (accepted difference D-SLIM).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub total_executed: usize,
    pub success_count: usize,
    pub failure_count: usize,
    /// Pruned and disabled nodes, sorted.
    pub skipped_node_ids: Vec<String>,
    /// Node ids in the order their results were recorded: pins the executor's queue order (rule E5).
    pub execution_order: Vec<String>,
    pub nodes: BTreeMap<String, NodeReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prepared: Option<PreparedOut>,
    /// Saved files the adapter opens (a manual run's `openInWindows` / `openInViewer`), in the order they were saved.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub opens: Vec<crate::context::OpenRequest>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExecuteGraphResponse {
    pub engine: &'static str,
    pub runs: Vec<RunResult>,
    /// A vanilla DB cache block failed its checksum while reading: the adapter runs TS's discard path.
    #[serde(rename = "vanillaDbCacheCorrupt", skip_serializing_if = "std::ops::Not::not")]
    pub vanilla_db_cache_corrupt: bool,
    #[serde(rename = "vanillaDbCacheCorruptReason", skip_serializing_if = "Option::is_none")]
    pub vanilla_db_cache_corrupt_reason: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FlowsError {
    /// Node types the engine does not cover, sorted.
    UnsupportedNodeTypes(Vec<String>),
    Invalid(String),
    Cancelled,
}

impl From<Cancelled> for FlowsError {
    fn from(_: Cancelled) -> Self {
        FlowsError::Cancelled
    }
}

/// The node types of every run that are not in `covered`, de-duplicated and sorted.
pub fn uncovered_node_types(runs: &[RunRequest], covered: &[&str]) -> Vec<String> {
    let mut types: Vec<String> = Vec::new();
    for node in runs.iter().flat_map(|run| run.nodes.iter()) {
        if !covered.contains(&node.node_type.as_str()) && !types.contains(&node.node_type) {
            types.push(node.node_type.clone());
        }
    }

    types.sort_by(|a, b| cmp_utf16(a, b));
    types
}

fn report<P: FlowPayload>(result: &NodeResult<P>, include_node_data: bool) -> NodeReport {
    NodeReport {
        success: result.success,
        error: result.error.clone(),
        warnings: result.warnings.clone().filter(|warnings| !warnings.is_empty()),
        taint: result.taint.clone().unwrap_or_else(crate::taint::unverified_result),
        partial_save_refusal: result.partial_save_refusal.then_some(true),
        failed_replacement_save: result.failed_replacement_save.clone(),
        data: include_node_data.then(|| result.data.as_ref().map(P::to_node_data_json)).flatten(),
        else_data: include_node_data.then(|| result.else_data.as_ref().map(P::to_node_data_json)).flatten(),
        multi_outputs: include_node_data
            .then(|| {
                result
                    .multi_outputs
                    .as_ref()
                    .map(|outputs| outputs.iter().map(|(key, value)| (key.clone(), value.to_node_data_json())).collect())
            })
            .flatten(),
        active_output_handles: if include_node_data { result.active_output_handles.clone() } else { None },
    }
}

impl ExecuteGraphRequest {
    pub fn into_context(self) -> Result<FlowContext, FlowsError> {
        let determinism = Determinism::from_spec(self.deterministic.as_ref(), self.utc_offset_minutes as i32).map_err(FlowsError::Invalid)?;
        let mod_load_order = self.mod_load_order.unwrap_or_else(|| self.app_data.enabled_mods.iter().map(|item| item.path.clone()).collect());
        let env = Arc::new(FlowEnvironment {
            kind: self.context,
            game_path: self.game_path,
            data_folder: self.data_folder,
            mods_folder: self.mods_folder,
            app_data: self.app_data,
            schemas: self.schemas,
            default_table_versions: self.default_table_versions,
            mod_load_order,
            native_patch_packs: self.native_patch_packs,
            deep_clone_references: self.deep_clone_references,
            vanilla_db_cache_path: self.vanilla_db_cache_path,
            vanilla_pack_index: self.vanilla_pack_index,
            onnx_runtime_path: self.onnx_runtime_path,
        });
        Ok(FlowContext::new(env, determinism))
    }
}

/// Runs every run of the request in order on one clock, random stream and counter state, one context per `freshContext`.
pub fn execute_request<P: FlowPayload, A: NodeActions<P>>(
    mut request: ExecuteGraphRequest,
    covered_node_types: &[&str],
    actions: &mut A,
    cancelled: &dyn Fn() -> bool,
) -> Result<ExecuteGraphResponse, FlowsError> {
    let uncovered = uncovered_node_types(&request.runs, covered_node_types);
    if !uncovered.is_empty() {
        return Err(FlowsError::UnsupportedNodeTypes(uncovered));
    }
    let include_node_data = request.include_node_data;
    let node_data_ids = request.node_data_ids.take();
    let requests = std::mem::take(&mut request.runs);
    let mut ctx = request.into_context()?;
    let env = Arc::clone(&ctx.env);
    let mut runs = Vec::with_capacity(requests.len());
    for (index, run) in requests.into_iter().enumerate() {
        if index > 0 && run.fresh_context {
            ctx.start_new_context();
        }
        ctx.flow_file_name = run.flow_file_name.clone();
        ctx.flow_source_pack_path = run.flow_source_pack_path.clone();
        ctx.flow_source_pack_name = run.flow_source_pack_name.clone();
        let mut nodes = run.nodes;
        let mut connections = run.connections;
        let mut node_configs = run.node_configs;
        let mut prepared = None;
        if let Some(prepare) = &run.prepare {
            let flow = FlowData { nodes, connections, options: Some(prepare.options.clone()) };
            let flow_file_name = run.flow_file_name.as_deref().unwrap_or("");
            let out = prepare_flow(flow_file_name, &flow, &prepare.pack_name, prepare.option_values.as_ref(), &env.schemas);
            nodes = out.nodes;
            connections = out.connections;
            node_configs = Some(out.node_configs);
            prepared = Some(PreparedOut { nodes: nodes.clone(), connections: connections.clone(), node_configs: node_configs.clone().unwrap_or_default() });
        }
        let result = execute_graph(
            &GraphRun { nodes: &nodes, connections: &connections, node_configs: node_configs.as_ref(), reset_counters: run.reset_counters },
            &mut ctx,
            actions,
            cancelled,
        )?;
        let mut skipped = result.skipped_node_ids.clone();
        skipped.sort_by(|a, b| cmp_utf16(a, b));
        runs.push(RunResult {
            success: result.success,
            error: result.error.clone(),
            total_executed: result.total_executed,
            success_count: result.success_count,
            failure_count: result.failure_count,
            skipped_node_ids: skipped,
            execution_order: result.results.iter().map(|(id, _)| id.clone()).collect(),
            nodes: result
                .results
                .iter()
                .map(|(id, node)| (id.clone(), report(node, include_node_data && node_data_ids.as_ref().is_none_or(|ids| ids.contains(id)))))
                .collect(),
            prepared,
            opens: std::mem::take(&mut ctx.opens),
        });
    }
    Ok(ExecuteGraphResponse {
        engine: "rust",
        runs,
        vanilla_db_cache_corrupt: ctx.vanilla_db_cache_corrupt.is_some(),
        vanilla_db_cache_corrupt_reason: ctx.vanilla_db_cache_corrupt.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::NodeCall;
    use crate::json::obj;
    use crate::{EngineNodes, COVERED_NODE_TYPES};

    fn request(runs: &str, extra: &str) -> ExecuteGraphRequest {
        let text = format!(
            r#"{{"context":"manual","gamePath":"G","dataFolder":"G/data","modsFolder":"M",
            "appData":{{"currentGame":"wh3","enabledMods":[],"allMods":[],"allVanillaPackNames":[],"moddersPrefix":""}},
            "schemas":{{}},"runs":{runs}{extra}}}"#
        );
        serde_json::from_str(&text).unwrap()
    }

    /// Draws one random number and one counter per node, so continuity across runs is observable.
    #[derive(Default)]
    struct Probe {
        seen: Vec<(String, f64, usize, bool, Option<String>)>,
    }

    impl NodeActions<Json> for Probe {
        fn execute(&mut self, ctx: &mut FlowContext, call: NodeCall<'_, Json>) -> Result<NodeResult<Json>, String> {
            let random = ctx.determinism.rng.next_f64();
            let used = ctx.counters.used.entry("col".into()).or_default();
            used.numbers.insert(used.numbers.len() as u64);
            self.seen.push((call.node_id.to_string(), random, used.numbers.len(), ctx.is_manual_run, ctx.flow_file_name.clone()));
            Ok(NodeResult::ok(Some(obj([("id", call.node_id.into())]))))
        }
        fn read_schema_output(&mut self, _: &mut FlowContext, _: &str, _: Option<&Json>, _: &str) -> Result<Json, String> {
            Err("no schema".into())
        }
    }

    const ONE_NODE: &str = r#"{"id":"a","type":"probe","data":{}}"#;

    #[test]
    fn the_real_engine_refuses_every_node_type_it_does_not_cover_and_lists_them_sorted() {
        let runs = format!(
            r#"[{{"nodes":[{ONE_NODE},{{"id":"b","type":"anothernode","data":{{}}}},{{"id":"c","type":"anothernode","data":{{}}}}],"connections":[]}},
            {{"nodes":[{{"id":"d","type":"unknownnode","data":{{}}}}],"connections":[]}}]"#
        );
        let error = execute_request(request(&runs, ""), COVERED_NODE_TYPES, &mut EngineNodes, &|| false).unwrap_err();
        assert_eq!(error, FlowsError::UnsupportedNodeTypes(vec!["anothernode".into(), "probe".into(), "unknownnode".into()]));
        // A type the caller declares covered is let through.
        let error = execute_request(request(&runs, ""), &["probe", "anothernode"], &mut Probe::default(), &|| false).unwrap_err();
        assert_eq!(error, FlowsError::UnsupportedNodeTypes(vec!["unknownnode".into()]));
    }

    /// The launch path has no up-front refusal (`execute_graph` is called directly): an unknown type fails only that node.
    #[test]
    fn an_unknown_node_type_fails_only_its_node_when_the_caller_does_not_refuse_it() {
        let runs = r#"[{"nodes":[{"id":"u","type":"unknownnode","data":{}}],"connections":[]}]"#;
        let response = execute_request(request(runs, ""), &["unknownnode"], &mut EngineNodes, &|| false).unwrap();
        let node = &response.runs[0].nodes["u"];
        assert!(!node.success);
        assert_eq!(node.error.as_deref(), Some("Node type 'unknownnode' is not implemented by the Rust flow engine"));
    }

    #[test]
    fn an_empty_graph_runs_and_reports_the_graph_level_error() {
        let response =
            execute_request(request(r#"[{"nodes":[],"connections":[]}]"#, ""), COVERED_NODE_TYPES, &mut EngineNodes, &|| false).unwrap();
        assert_eq!(response.engine, "rust");
        let run = &response.runs[0];
        assert!(!run.success);
        assert_eq!(run.error.as_deref(), Some("No starting nodes found in the graph"));
        assert_eq!((run.total_executed, run.success_count, run.failure_count), (0, 0, 0));
        assert!(run.nodes.is_empty() && run.execution_order.is_empty() && run.skipped_node_ids.is_empty());
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["engine"], "rust");
        assert_eq!(json["runs"][0]["skippedNodeIds"], serde_json::json!([]));
    }

    #[test]
    fn runs_share_the_clock_random_stream_and_counters_across_fresh_contexts() {
        let run = |extra: &str| format!(r#"{{"nodes":[{ONE_NODE}],"connections":[]{extra}}}"#);
        let runs = format!(
            "[{},{},{}]",
            run(r#","flowFileName":"one","resetCounters":false"#),
            run(r#","flowFileName":"two","freshContext":true,"resetCounters":false"#),
            run(r#","flowFileName":"three","resetCounters":true"#)
        );
        let deterministic = r#","deterministic":{"nowIso":"2026-12-04T10:05:33.000Z","randomSeed":24301,"timeZone":"UTC"}"#;
        let mut probe = Probe::default();
        execute_request(request(&runs, deterministic), &["probe"], &mut probe, &|| false).unwrap();
        let mut expected = crate::determinism::Rng::new(24301.0);
        assert_eq!(probe.seen[0].1, expected.next_f64());
        assert_eq!(probe.seen[1].1, expected.next_f64());
        assert_eq!(probe.seen[2].1, expected.next_f64());
        // Counters carry over a fresh context and are cleared by `resetCounters`.
        assert_eq!(probe.seen.iter().map(|seen| seen.2).collect::<Vec<_>>(), [1, 2, 1]);
        assert_eq!(probe.seen.iter().map(|seen| seen.4.clone().unwrap()).collect::<Vec<_>>(), ["one", "two", "three"]);
        assert!(probe.seen.iter().all(|seen| seen.3));
    }

    #[test]
    fn node_data_only_comes_back_when_asked() {
        let runs = format!(r#"[{{"nodes":[{ONE_NODE}],"connections":[]}}]"#);
        let slim = execute_request(request(&runs, ""), &["probe"], &mut Probe::default(), &|| false).unwrap();
        let slim_json = serde_json::to_value(&slim).unwrap();
        assert!(slim_json["runs"][0]["nodes"]["a"].get("data").is_none());
        let full = execute_request(request(&runs, r#","includeNodeData":true"#), &["probe"], &mut Probe::default(), &|| false).unwrap();
        let full_json = serde_json::to_value(&full).unwrap();
        assert_eq!(full_json["runs"][0]["nodes"]["a"]["data"], serde_json::json!({"id":"a"}));
        // Both carry the taint record the parity harness compares.
        assert_eq!(full_json["runs"][0]["nodes"]["a"]["taint"], serde_json::json!({"data":{"base":[]},"else":{"base":[]}}));
        assert_eq!(slim_json["runs"][0]["nodes"]["a"]["success"], true);
    }

    #[test]
    fn a_missing_taint_record_counts_as_unverified_in_the_report() {
        let result: NodeResult<Json> = NodeResult::failure("x");
        let report = report(&result, false);
        assert_eq!(report.taint.data.base[0].unverified, Some(true));
    }

    #[test]
    fn a_cancelled_request_is_cancelled() {
        let runs = format!(r#"[{{"nodes":[{ONE_NODE}],"connections":[]}}]"#);
        let error = execute_request(request(&runs, ""), &["probe"], &mut Probe::default(), &|| true).unwrap_err();
        assert_eq!(error, FlowsError::Cancelled);
    }

    #[test]
    fn a_bad_pinned_instant_is_invalid() {
        let runs = r#"[{"nodes":[],"connections":[]}]"#;
        let bad = r#","deterministic":{"nowIso":"yesterday","randomSeed":1,"timeZone":"UTC"}"#;
        let error = execute_request(request(runs, bad), &[], &mut EngineNodes, &|| false).unwrap_err();
        assert!(matches!(error, FlowsError::Invalid(message) if message.contains("nowIso")));
    }

    /// The S7-0 `prepare-flow-options` fixture: today's TypeScript `prepareFlow` result is the golden.
    #[test]
    fn prepare_flow_matches_the_prepare_flow_options_fixture() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test/fixtures/flowParity/prepare-flow-options");
        let read = |name: &str| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(folder.join(name)).unwrap()).unwrap()
        };
        let graph = read("graph.json");
        let golden = read("golden.json");
        let run = graph["runs"][0].clone();
        let prepare = run["prepare"].clone();
        let text = format!(
            r#"{{"context":"launch","gamePath":"G","dataFolder":"G/data","modsFolder":"M",
            "appData":{{"currentGame":"wh3","enabledMods":[],"allMods":[],"allVanillaPackNames":[],"moddersPrefix":""}},
            "schemas":{},"runs":[{}]}}"#,
            graph["environment"]["schemas"], run
        );
        let request: ExecuteGraphRequest = serde_json::from_str(&text).unwrap();
        assert_eq!(request.runs[0].prepare.as_ref().unwrap().pack_name, prepare["packName"]);
        let response = execute_request(request, &[
            "packfilesdropdown", "packedfiles", "removepacksource", "tableselectiondropdown", "filter", "textsurround",
            "groupbycolumns", "groupedcolumnstotext", "savechanges",
        ], &mut Probe::default(), &|| false)
        .unwrap();
        let prepared = serde_json::to_value(response.runs[0].prepared.as_ref().unwrap()).unwrap();
        let expected = &golden["observation"]["runs"][0]["prepared"];
        assert_eq!(prepared["nodes"], expected["nodes"]);
        assert_eq!(prepared["connections"], expected["connections"]);
        assert_eq!(prepared["nodeConfigs"], expected["nodeConfigs"]);
    }
}
