//! The executor rules E1 to E17 of the S7-A audit, with stub node actions.
use std::collections::HashMap;
use std::sync::Arc;

use crate::context::{AppData, FlowContext, FlowEnvironment, RunKind};
use crate::determinism::Determinism;
use crate::executor::{execute_graph, Cancelled, GraphResult, GraphRun, NodeActions, NodeCall};
use crate::json::{obj, Json, JsonObject};
use crate::model::{InputData, NodeResult, SerializedConnection, SerializedNode};
use crate::taint::{DataTaint, PartialSource};

/// What a node saw when it ran.
#[derive(Clone, Debug)]
struct Seen {
    id: String,
    text_value: String,
    config: Option<Json>,
    input: Json,
    input_taint_single: Option<DataTaint>,
    input_taint_list: Option<Vec<DataTaint>>,
}

type Behavior = Box<dyn Fn(&mut NodeCall<'_, Json>) -> Result<NodeResult<Json>, String>>;

#[derive(Default)]
struct Stub {
    seen: Vec<Seen>,
    /// Per node id; the default succeeds with `{"id": <id>}`.
    behaviors: HashMap<String, Behavior>,
    schema_calls: Vec<(String, Option<Json>, String)>,
}

impl Stub {
    fn on(&mut self, id: &str, behavior: impl Fn(&mut NodeCall<'_, Json>) -> Result<NodeResult<Json>, String> + 'static) {
        self.behaviors.insert(id.to_string(), Box::new(behavior));
    }
    fn order(&self) -> Vec<&str> {
        self.seen.iter().map(|seen| seen.id.as_str()).collect()
    }
    fn input_of(&self, id: &str) -> &Json {
        &self.seen.iter().find(|seen| seen.id == id).unwrap_or_else(|| panic!("{id} did not run")).input
    }
}

fn input_json(input: &InputData<Json>) -> Json {
    match input {
        InputData::Null => Json::Null,
        InputData::One(payload) => payload.clone(),
        InputData::List(items) => Json::Arr(items.iter().map(|item| item.clone().unwrap_or(Json::Null)).collect()),
        InputData::NativePatchInputs(tables) => obj([
            ("type", "NativePatchFlowInputs".into()),
            ("tables", Json::Obj(tables.iter().map(|(key, value)| (key.clone(), value.clone().unwrap_or(Json::Null))).collect())),
        ]),
    }
}

impl NodeActions<Json> for Stub {
    fn execute(&mut self, _ctx: &mut FlowContext, mut call: NodeCall<'_, Json>) -> Result<NodeResult<Json>, String> {
        self.seen.push(Seen {
            id: call.node_id.to_string(),
            text_value: call.text_value.to_string(),
            config: call.config.cloned(),
            input: input_json(call.input),
            input_taint_single: call.scope.input.single.clone(),
            input_taint_list: call.scope.input.list.clone(),
        });
        match self.behaviors.get(call.node_id) {
            Some(behavior) => behavior(&mut call),
            None => Ok(NodeResult::ok(Some(obj([("id", call.node_id.into())])))),
        }
    }

    fn read_schema_output(
        &mut self,
        _ctx: &mut FlowContext,
        table_name: &str,
        source_config: Option<&Json>,
        source_text: &str,
    ) -> Result<Json, String> {
        self.schema_calls.push((table_name.to_string(), source_config.cloned(), source_text.to_string()));
        Ok(obj([("type", "Schema".into()), ("table", table_name.into())]))
    }
}

fn node(id: &str, node_type: &str) -> SerializedNode {
    node_with(id, node_type, "{}")
}

fn node_with(id: &str, node_type: &str, data: &str) -> SerializedNode {
    let data = Json::parse(data).unwrap();
    SerializedNode::new(
        obj([("id", id.into()), ("type", node_type.into()), ("data", data)]).as_obj().unwrap().clone(),
    )
}

fn disabled(id: &str, node_type: &str) -> SerializedNode {
    node_with(id, node_type, r#"{"isDisabled":true}"#)
}

/// `source[:handle] -> target[:handle]`; `id` is the connection id ("" leaves it out).
fn edge(id: &str, source: &str, target: &str) -> SerializedConnection {
    let split = |text: &str| match text.split_once(':') {
        Some((node, handle)) => (node.to_string(), Some(handle.to_string())),
        None => (text.to_string(), None),
    };
    let (source_id, source_handle) = split(source);
    let (target_id, target_handle) = split(target);
    let mut raw = JsonObject::new();
    if !id.is_empty() {
        raw.insert("id", id.into());
    }
    raw.insert("sourceId", source_id.into());
    raw.insert("targetId", target_id.into());
    if let Some(handle) = source_handle {
        raw.insert("sourceHandle", handle.into());
    }
    if let Some(handle) = target_handle {
        raw.insert("targetHandle", handle.into());
    }
    SerializedConnection::new(raw)
}

fn wire(source: &str, target: &str) -> SerializedConnection {
    edge("", source, target)
}

fn context() -> FlowContext {
    let env = Arc::new(FlowEnvironment {
        kind: RunKind::Manual,
        game_path: String::new(),
        data_folder: String::new(),
        mods_folder: String::new(),
        app_data: AppData {
            current_game: "wh3".into(),
            enabled_mods: vec![],
            all_mods: vec![],
            all_vanilla_pack_names: vec![],
            modders_prefix: String::new(),
        },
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

fn run_with(
    stub: &mut Stub,
    nodes: &[SerializedNode],
    connections: &[SerializedConnection],
    configs: Option<&JsonObject>,
) -> GraphResult<Json> {
    let mut ctx = context();
    execute_graph(
        &GraphRun { nodes, connections, node_configs: configs, reset_counters: true },
        &mut ctx,
        stub,
        &|| false,
    )
    .unwrap()
}

fn run(stub: &mut Stub, nodes: &[SerializedNode], connections: &[SerializedConnection]) -> GraphResult<Json> {
    run_with(stub, nodes, connections, None)
}

fn ids(result: &GraphResult<Json>) -> Vec<&str> {
    result.results.iter().map(|(id, _)| id.as_str()).collect()
}

fn source(file: &str) -> PartialSource {
    PartialSource { file: file.into(), pack: None, reason: "cut off".into(), unverified: None }
}

#[test]
fn e1_counters_reset_only_when_asked_and_a_fresh_run_keeps_them_otherwise() {
    let nodes = [node("a", "x")];
    for (reset, expect_kept) in [(true, false), (false, true)] {
        let mut ctx = context();
        ctx.counters.used.entry("col".into()).or_default().numbers.insert(7);
        ctx.counters.taint.read_and_merge(&mut crate::taint::TaintScope::new(crate::taint::InputTaint::single(DataTaint::base(vec![source("f")]))), "col");
        execute_graph(
            &GraphRun { nodes: &nodes, connections: &[], node_configs: None, reset_counters: reset },
            &mut ctx,
            &mut Stub::default(),
            &|| false,
        )
        .unwrap();
        assert_eq!(ctx.counters.used.contains_key("col"), expect_kept);
        // The counter taint goes with the numbers.
        let mut probe = crate::taint::TaintScope::new(Default::default());
        ctx.counters.taint.read_and_merge(&mut probe, "col");
        assert_eq!(!probe.reads.is_empty(), expect_kept);
    }
}

#[test]
fn e2_a_connection_without_an_id_is_identified_by_its_endpoints() {
    assert_eq!(wire("a:out", "b:in").key(), "a|out|b|in");
    assert_eq!(wire("a", "b").key(), "a||b|");
    assert_eq!(edge("c1", "a", "b").key(), "c1");
    // Two id-less edges to different targets are different edges: pruning one leaves the other.
    let mut stub = Stub::default();
    stub.on("branch", |_| {
        let mut result = NodeResult::ok(None);
        result.active_output_handles = Some(vec!["true".into()]);
        Ok(result)
    });
    let nodes = [node("branch", "conditionalbranch"), node("yes", "x"), node("no", "x")];
    let result = run(&mut stub, &nodes, &[wire("branch:true", "yes"), wire("branch:false", "no")]);
    assert_eq!(ids(&result), ["branch", "yes"]);
    assert_eq!(result.skipped_node_ids, ["no"]);
}

#[test]
fn e3_schema_connections_are_declarations_not_dependencies() {
    // `rows` feeds the patch and the patch declares a schema `rows` reads: a cycle that is not one.
    let nodes = [node("rows", "x"), node("patch", "nativepatch"), node("reader", "x")];
    let connections = [
        edge("e1", "rows", "patch:input-table:units"),
        edge("e2", "patch:output-schema:units", "reader"),
        edge("e3", "patch:output-schema:units", "rows"),
    ];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    // Starting nodes ignore schema edges, so `rows` and `reader` both start, `patch` follows `rows`.
    assert_eq!(ids(&result), ["rows", "reader", "patch"]);
    assert_eq!(stub.input_of("reader"), &obj([("type", "Schema".into()), ("table", "units".into())]));
    // Each (source, handle) is computed once, however many nodes read it.
    assert_eq!(stub.schema_calls.len(), 1);
    assert_eq!(stub.schema_calls[0].0, "units");
}

#[test]
fn e4_no_starting_node_is_a_graph_level_error() {
    let nodes = [node("a", "x"), node("b", "x")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &[wire("a", "b"), wire("b", "a")]);
    assert!(!result.success);
    assert_eq!(result.error.as_deref(), Some("No starting nodes found in the graph"));
    assert_eq!((result.total_executed, result.success_count, result.failure_count), (0, 0, 0));
    assert!(result.results.is_empty() && stub.seen.is_empty());
    let empty = run(&mut stub, &[], &[]);
    assert_eq!(empty.error.as_deref(), Some("No starting nodes found in the graph"));
}

#[test]
fn e5_nodes_run_in_a_fifo_by_completion_not_in_topological_order() {
    // a -> b, a -> c, b -> d, c -> d, and an unrelated start `s`: queue a, s | b, c (from a) | d after c.
    let nodes = [node("a", "x"), node("b", "x"), node("c", "x"), node("d", "x"), node("s", "x")];
    let connections = [wire("a", "b"), wire("a", "c"), wire("b", "d"), wire("c", "d")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(stub.order(), ["a", "s", "b", "c", "d"]);
    assert_eq!(ids(&result), ["a", "s", "b", "c", "d"]);
    // The starting nodes are the nodes in array order.
    let nodes = [node("z", "x"), node("y", "x")];
    let mut stub = Stub::default();
    run(&mut stub, &nodes, &[]);
    assert_eq!(stub.order(), ["z", "y"]);
}

#[test]
fn e5_a_node_queued_twice_runs_once() {
    // `d` is queued by b and by c once both are done... and by b alone when c is dead; either way once.
    let nodes = [node("a", "x"), node("b", "x"), node("c", "x"), node("d", "x")];
    let connections = [wire("a", "b"), wire("a", "c"), wire("b", "d"), wire("c", "d")];
    let mut stub = Stub::default();
    run(&mut stub, &nodes, &connections);
    assert_eq!(stub.order().iter().filter(|id| **id == "d").count(), 1);
}

#[test]
fn e6_a_failed_node_never_queues_its_targets() {
    let mut stub = Stub::default();
    stub.on("bad", |_| Ok(NodeResult::failure("nope")));
    let nodes = [node("a", "x"), node("bad", "x"), node("after", "x"), node("join", "x")];
    let connections = [wire("a", "bad"), wire("a", "join"), wire("bad", "after"), wire("bad", "join")];
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(ids(&result), ["a", "bad"]);
    assert_eq!((result.success, result.success_count, result.failure_count, result.total_executed), (false, 1, 1, 2));
    assert_eq!(result.results[1].1.error.as_deref(), Some("nope"));
    // A source that failed BEFORE its sibling finished still blocks the join: a failed dependency is never satisfied.
    let mut stub = Stub::default();
    stub.on("bad", |_| Ok(NodeResult::failure("nope")));
    let nodes = [node("bad", "x"), node("ok", "x"), node("join", "x")];
    let result = run(&mut stub, &nodes, &[wire("bad", "join"), wire("ok", "join")]);
    assert_eq!(ids(&result), ["bad", "ok"]);
}

#[test]
fn e7_disabled_nodes_are_skipped_without_a_result_and_stop_their_chain() {
    let nodes = [node("a", "x"), disabled("off", "x"), node("child", "x"), node("grandchild", "x")];
    let connections = [wire("a", "off"), wire("off", "child"), wire("child", "grandchild")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(ids(&result), ["a"]);
    assert_eq!(result.skipped_node_ids, ["off"]);
    assert!(result.success);
}

#[test]
fn e7_d_b3_a_join_fed_by_a_disabled_node_and_a_live_node_runs() {
    let nodes = [node("a", "x"), disabled("off", "x"), node("live", "x"), node("join", "x"), node("tail", "x")];
    let connections = [wire("a", "off"), wire("a", "live"), wire("off", "join"), wire("live", "join"), wire("join", "tail")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(ids(&result), ["a", "live", "join", "tail"]);
    assert_eq!(result.skipped_node_ids, ["off"]);
    // The join sees only the live input: the disabled node's edge is not live.
    assert_eq!(stub.input_of("join"), &obj([("id", "live".into())]));
    // The same graph without the disabled node runs in the same order.
    let mut plain = Stub::default();
    let nodes = [node("a", "x"), node("live", "x"), node("join", "x"), node("tail", "x")];
    let connections = [wire("a", "live"), wire("live", "join"), wire("join", "tail")];
    let reference = run(&mut plain, &nodes, &connections);
    assert_eq!(ids(&reference), ids(&result));
}

#[test]
fn e7_a_join_whose_only_inputs_are_disabled_never_runs() {
    let nodes = [disabled("off", "x"), node("join", "x")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &[wire("off", "join")]);
    assert!(result.results.is_empty());
    assert_eq!(result.skipped_node_ids, ["off"]);
}

#[test]
fn e8_the_text_value_comes_from_the_config_the_request_or_the_serializer() {
    let nodes = [
        node_with("typed", "packedfiles", r#"{"textValue":"serialized.pack"}"#),
        node_with("str", "packedfiles", r#"{"textValue":"ignored"}"#),
        node_with("obj", "savechanges", r#"{"packName":"p"}"#),
        node_with("nul", "packedfiles", r#"{"textValue":"ignored"}"#),
    ];
    let configs = Json::parse(r#"{"str":"from-config","obj":{"packName":"cfg"},"nul":null}"#).unwrap().as_obj().unwrap().clone();
    let mut stub = Stub::default();
    run_with(&mut stub, &nodes, &[], Some(&configs));
    let seen = |id: &str| stub.seen.iter().find(|seen| seen.id == id).unwrap();
    // No entry: the serializer's text, and no config.
    assert_eq!(seen("typed").text_value, "serialized.pack");
    assert_eq!(seen("typed").config, None);
    // A string config is the text.
    assert_eq!(seen("str").text_value, "from-config");
    // An object config is passed as it is and the text is empty.
    assert_eq!(seen("obj").text_value, "");
    assert_eq!(seen("obj").config, Some(Json::parse(r#"{"packName":"cfg"}"#).unwrap()));
    // An explicit null is a config too.
    assert_eq!(seen("nul").text_value, "");
    assert_eq!(seen("nul").config, Some(Json::Null));
    // Without nodeConfigs at all every node uses the serializer.
    let mut plain = Stub::default();
    run(&mut plain, &nodes[..1], &[]);
    assert_eq!(plain.seen[0].text_value, "serialized.pack");
}

#[test]
fn e9_schema_outputs_are_read_with_the_source_nodes_config_and_text() {
    let nodes = [node_with("patch", "nativepatch", r#"{"templatePath":"t.json"}"#), node("reader", "x")];
    let connections = [edge("e", "patch:output-schema:main_units_tables", "reader")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    // `patch` has no incoming edge, so it starts too; the schema edge does not make `reader` wait for it.
    assert_eq!(ids(&result), ["patch", "reader"]);
    let (table, config, text) = &stub.schema_calls[0];
    assert_eq!(table, "main_units_tables");
    assert_eq!(config, &None);
    assert!(text.starts_with(r#"{"selectedPackName":"","templatePath":"t.json""#));
}

#[test]
fn e10_merge_nodes_get_every_non_null_upstream_payload_or_null() {
    let nodes = [node("a", "x"), node("b", "x"), node("m", "mergechanges"), node("lonely", "mergechanges")];
    let mut stub = Stub::default();
    stub.on("b", |_| Ok(NodeResult::ok(None)));
    let result = run(&mut stub, &nodes, &[wire("a", "m"), wire("b", "m"), wire("b", "lonely")]);
    assert_eq!(ids(&result).len(), 4);
    assert_eq!(stub.input_of("m"), &Json::Arr(vec![obj([("id", "a".into())])]));
    assert_eq!(stub.input_of("lonely"), &Json::Null);
}

fn table_selection(name: &str, files: &[&str]) -> Json {
    obj([
        ("type", "TableSelection".into()),
        ("tables", Json::Arr(vec![obj([("name", name.into())])])),
        ("sourceFiles", Json::Arr(files.iter().map(|path| obj([("path", (*path).into())])).collect())),
        ("tableCount", 1usize.into()),
    ])
}

#[test]
fn e10_save_changes_input_precedence_and_merge_rules() {
    let nodes = |extra: &[SerializedNode]| {
        let mut all = vec![node("t1", "x"), node("t2", "x"), node("text", "x"), node("c1", "x"), node("c2", "x"), node("plain", "x")];
        all.extend(extra.iter().cloned());
        all
    };
    let setup = |stub: &mut Stub| {
        stub.on("t1", |_| Ok(NodeResult::ok(Some(table_selection("a", &["p1", "p2"])))));
        stub.on("t2", |_| Ok(NodeResult::ok(Some(table_selection("b", &["p2"])))));
        stub.on("text", |_| Ok(NodeResult::ok(Some(obj([("type", "Text".into()), ("text", "hi".into())])))));
        stub.on("c1", |_| Ok(NodeResult::ok(Some(obj([("type", "ChangedColumnSelection".into()), ("n", 1usize.into())])))));
        stub.on("c2", |_| Ok(NodeResult::ok(Some(obj([("type", "ChangedColumnSelection".into()), ("n", 2usize.into())])))));
    };
    let case = |sources: &[&str]| {
        let mut stub = Stub::default();
        setup(&mut stub);
        let mut graph_nodes = nodes(&[node("save", "savechanges")]);
        graph_nodes.rotate_left(0);
        let connections: Vec<_> = sources.iter().map(|source| wire(source, "save")).collect();
        run(&mut stub, &graph_nodes, &connections);
        stub.input_of("save").clone()
    };
    // Text wins over everything, the first Text wins among several.
    assert_eq!(case(&["t1", "text", "c1"]).get("text"), Some(&"hi".into()));
    // Exactly one changed selection is that object; several are an array in connection order.
    assert_eq!(case(&["c1"]).get("n"), Some(&1usize.into()));
    assert_eq!(case(&["c2", "c1"]), Json::Arr(vec![case(&["c2"]), case(&["c1"])]));
    // Table selections are concatenated; source files are NOT de-duplicated here.
    let merged = case(&["t1", "t2"]);
    assert_eq!(merged.get("tableCount"), Some(&2usize.into()));
    assert_eq!(merged.get("sourceFiles").unwrap().as_arr().unwrap().len(), 3);
    // Changed selections beat table selections.
    assert_eq!(case(&["t1", "c1"]).get("type"), Some(&"ChangedColumnSelection".into()));
    // Anything else is null.
    assert_eq!(case(&["plain"]), Json::Null);
    assert_eq!(case(&[]), Json::Null);
}

#[test]
fn e10_save_changes_keeps_an_empty_table_selection() {
    let mut stub = Stub::default();
    stub.on("t", |_| Ok(NodeResult::ok(Some(obj([("type", "TableSelection".into()), ("tables", Json::Arr(vec![]))])))));
    run(&mut stub, &[node("t", "x"), node("save", "savechanges")], &[wire("t", "save")]);
    let input = stub.input_of("save");
    assert_eq!(input.get("type"), Some(&"TableSelection".into()));
    assert_eq!(input.get("tableCount"), Some(&0usize.into()));
}

#[test]
fn e10_lookup_and_read_tsv_pick_their_inputs_by_target_handle() {
    let nodes = [node("a", "x"), node("b", "x"), node("lookup", "lookup"), node("half", "lookup"), node("tsv", "readtsvfrompack"), node("nopack", "readtsvfrompack"), node("none", "readtsvfrompack")];
    let connections = [
        wire("a", "lookup:input-source"),
        wire("b", "lookup:input-index"),
        wire("a", "half:input-source"),
        wire("a", "tsv:input-schema"),
        wire("b", "tsv:input-packs"),
        wire("b", "nopack:input-schema"),
        wire("a", "none:input-packs"),
    ];
    let mut stub = Stub::default();
    run(&mut stub, &nodes, &connections);
    let a = obj([("id", "a".into())]);
    let b = obj([("id", "b".into())]);
    assert_eq!(stub.input_of("lookup"), &Json::Arr(vec![a.clone(), b.clone()]));
    assert_eq!(stub.input_of("half"), &Json::Null);
    assert_eq!(stub.input_of("tsv"), &Json::Arr(vec![a, b.clone()]));
    assert_eq!(stub.input_of("nopack"), &Json::Arr(vec![b, Json::Null]));
    assert_eq!(stub.input_of("none"), &Json::Null);
}

#[test]
fn e10_native_patch_collects_tables_by_input_socket_and_refuses_a_socket_wired_twice() {
    let nodes = [node("a", "x"), node("b", "x"), node("patch", "nativepatch"), node("twice", "nativepatch")];
    let connections = [
        wire("a", "patch:input-table:units"),
        wire("b", "patch:input-table:items"),
        wire("a", "patch:other"),
        wire("a", "twice:input-table:units"),
        wire("b", "twice:input-table:units"),
    ];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(
        stub.input_of("patch").to_json_string(),
        r#"{"type":"NativePatchFlowInputs","tables":{"units":{"id":"a"},"items":{"id":"b"}}}"#
    );
    // E13: the throw is a failed result of that node alone, and the node body never ran.
    let twice = &result.results.iter().find(|(id, _)| id == "twice").unwrap().1;
    assert!(!twice.success);
    assert_eq!(twice.error.as_deref(), Some("Native Patch input socket 'input-table:units' has more than one incoming connection"));
    assert!(twice.taint.is_none());
    assert!(!stub.order().contains(&"twice"));
    assert!(!result.success);
}

#[test]
fn e10_table_nodes_with_several_inputs_merge_tables_and_dedupe_source_files() {
    let mut stub = Stub::default();
    stub.on("t1", |_| Ok(NodeResult::ok(Some(table_selection("a", &["p1", "p2"])))));
    stub.on("t2", |_| Ok(NodeResult::ok(Some(table_selection("b", &["p2", "p3"])))));
    stub.on("empty", |_| Ok(NodeResult::ok(Some(obj([("type", "TableSelection".into()), ("tables", Json::Arr(vec![]))])))));
    let nodes = [node("t1", "x"), node("t2", "x"), node("empty", "x"), node("gen", "generaterows"), node("sole", "generaterows"), node("zero", "dumptotsv")];
    let connections = [wire("t1", "gen"), wire("t2", "gen"), wire("t1", "sole"), wire("empty", "zero"), wire("empty", "zero")];
    run(&mut stub, &nodes, &connections);
    let merged = stub.input_of("gen");
    assert_eq!(merged.get("tableCount"), Some(&2usize.into()));
    let paths: Vec<String> =
        merged.get("sourceFiles").unwrap().as_arr().unwrap().iter().map(|file| file.get("path").unwrap().to_js_string()).collect();
    assert_eq!(paths, ["p1", "p2", "p3"]);
    // One input is passed through unchanged; several inputs without any table are null.
    assert_eq!(stub.input_of("sole"), &table_selection("a", &["p1", "p2"]));
    assert_eq!(stub.input_of("zero"), &Json::Null);
}

#[test]
fn e10_other_nodes_take_the_last_incoming_edge() {
    let nodes = [node("a", "x"), node("b", "x"), node("c", "x"), node("sink", "x")];
    let mut stub = Stub::default();
    run(&mut stub, &nodes, &[wire("b", "sink"), wire("a", "sink"), wire("c", "sink")]);
    assert_eq!(stub.input_of("sink"), &obj([("id", "c".into())]));
}

#[test]
fn e11_else_and_multi_output_handles_select_the_payload() {
    let mut stub = Stub::default();
    stub.on("flt", |_| {
        let mut result = NodeResult::ok(Some(obj([("id", "main".into())])));
        result.else_data = Some(obj([("id", "else".into())]));
        Ok(result)
    });
    stub.on("noelse", |_| Ok(NodeResult::ok(Some(obj([("id", "main2".into())])))));
    stub.on("multi", |_| Ok(NodeResult::ok(Some(obj([("out1", obj([("id", "one".into())])), ("out2", Json::Null)])))));
    stub.on("notmulti", |_| Ok(NodeResult::ok(Some(obj([("out1", "ignored".into())])))));
    let nodes = [
        node("flt", "filter"),
        node("noelse", "filter"),
        node("multi", "multifilter"),
        node("notmulti", "filter"),
        node("t_else", "x"),
        node("t_noelse", "x"),
        node("t_main", "x"),
        node("t_out1", "x"),
        node("t_out2", "x"),
        node("t_missing", "x"),
        node("t_notmulti", "x"),
    ];
    let connections = [
        wire("flt:else", "t_else"),
        wire("noelse:else", "t_noelse"),
        wire("flt:true", "t_main"),
        wire("multi:out1", "t_out1"),
        wire("multi:out2", "t_out2"),
        wire("multi:out3", "t_missing"),
        wire("notmulti:out1", "t_notmulti"),
    ];
    run(&mut stub, &nodes, &connections);
    assert_eq!(stub.input_of("t_else"), &obj([("id", "else".into())]));
    // No elseData: the whole data.
    assert_eq!(stub.input_of("t_noelse"), &obj([("id", "main2".into())]));
    // A non-multi node ignores its handle; a multi node picks `data[handle] ?? null`.
    assert_eq!(stub.input_of("t_main"), &obj([("id", "main".into())]));
    assert_eq!(stub.input_of("t_out1"), &obj([("id", "one".into())]));
    assert_eq!(stub.input_of("t_out2"), &Json::Null);
    assert_eq!(stub.input_of("t_missing"), &Json::Null);
    assert_eq!(stub.input_of("t_notmulti"), &obj([("out1", "ignored".into())]));
}

#[test]
fn e12_active_output_handles_prune_the_other_branch_and_a_join_survives() {
    let mut stub = Stub::default();
    stub.on("branch", |_| {
        let mut result = NodeResult::ok(Some(obj([("id", "branch".into())])));
        result.active_output_handles = Some(vec!["true".into()]);
        Ok(result)
    });
    let nodes = [
        node("branch", "conditionalbranch"),
        node("yes", "x"),
        node("no", "x"),
        node("no_child", "x"),
        node("join", "x"),
        node("no_only", "x"),
    ];
    let connections = [
        wire("branch:true", "yes"),
        wire("branch:false", "no"),
        wire("no", "no_child"),
        wire("branch:false", "join"),
        wire("yes", "join"),
        wire("no_child", "no_only"),
    ];
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(ids(&result), ["branch", "yes", "join"]);
    // The whole pruned branch is skipped (insertion order), the join with a live edge is not.
    assert_eq!(result.skipped_node_ids, ["no", "no_child", "no_only"]);
    // The join's input is only its live edge.
    assert_eq!(stub.input_of("join"), &obj([("id", "yes".into())]));
    assert!(result.success);
}

/// Runs a graph whose "if" node continues through `yes` only.
fn run_if(nodes: &[SerializedNode], connections: &[SerializedConnection]) -> GraphResult<Json> {
    let mut stub = Stub::default();
    stub.on("if", |_| {
        let mut result = NodeResult::ok(None);
        result.active_output_handles = Some(vec!["yes".to_string()]);
        Ok(result)
    });
    run(&mut stub, nodes, connections)
}

#[test]
fn e12_pruning_a_very_deep_chain_does_not_overflow_the_stack() {
    let ids: Vec<String> = (0..100_000).map(|i| format!("n{i}")).collect();
    let mut nodes = vec![node("if", "t")];
    nodes.extend(ids.iter().map(|id| node(id, "t")));
    let mut connections = vec![wire("if:no", &ids[0])];
    connections.extend(ids.windows(2).map(|pair| wire(&pair[0], &pair[1])));
    let result = run_if(&nodes, &connections);
    assert_eq!(result.total_executed, 1);
    assert_eq!(result.skipped_node_ids, ids);
}

#[test]
fn e12_pruning_skips_depth_first_and_stops_at_live_parents_and_cycles() {
    let nodes: Vec<_> = ["if", "live", "a", "b", "c", "d", "shared", "tail", "loop1", "loop2"]
        .iter()
        .map(|id| node(id, "t"))
        .collect();
    let connections = [
        wire("if:no", "a"),
        wire("if:yes", "live"),
        wire("a", "b"),
        wire("a", "c"),
        // `d` has two dead parents: it is skipped after the second, before `a`'s next edge.
        wire("b", "d"),
        wire("c", "d"),
        wire("a", "shared"),
        wire("live", "shared"),
        wire("shared", "tail"),
        // A cycle: its back edge counts as a live way in.
        wire("d", "loop1"),
        wire("loop1", "loop2"),
        wire("loop2", "loop1"),
    ];
    let result = run_if(&nodes, &connections);
    // The cycle is neither skipped nor run.
    assert_eq!(result.skipped_node_ids, ["a", "b", "c", "d"]);
    assert_eq!(ids(&result), ["if", "live", "shared", "tail"]);

    let entered_cycle = [wire("if:no", "loop1"), wire("loop1", "loop2"), wire("loop2", "loop1"), wire("if:yes", "live")];
    let result = run_if(&nodes[..2].iter().chain(&nodes[8..]).cloned().collect::<Vec<_>>(), &entered_cycle);
    assert!(result.skipped_node_ids.is_empty(), "the back edge keeps the cycle's entry alive");
}

#[test]
fn e12_an_edge_with_no_source_handle_is_pruned_when_the_handle_list_does_not_contain_the_empty_handle() {
    let mut stub = Stub::default();
    stub.on("branch", |_| {
        let mut result = NodeResult::ok(None);
        result.active_output_handles = Some(vec!["true".into()]);
        Ok(result)
    });
    let result = run(&mut stub, &[node("branch", "x"), node("plain", "x")], &[wire("branch", "plain")]);
    assert_eq!(ids(&result), ["branch"]);
    assert_eq!(result.skipped_node_ids, ["plain"]);
}

#[test]
fn e13_a_node_that_throws_fails_alone_and_has_no_taint_record() {
    let mut stub = Stub::default();
    stub.on("boom", |_| Err("kaput".into()));
    stub.on("empty", |_| Err(String::new()));
    let nodes = [node("a", "x"), node("boom", "x"), node("empty", "x"), node("after", "x")];
    let result = run(&mut stub, &nodes, &[wire("boom", "after")]);
    let get = |id: &str| &result.results.iter().find(|(key, _)| key == id).unwrap().1;
    assert_eq!(get("boom").error.as_deref(), Some("kaput"));
    assert_eq!(get("empty").error.as_deref(), Some("Unknown error"));
    assert!(get("boom").taint.is_none());
    assert!(get("a").taint.is_some());
    assert!(!ids(&result).contains(&"after"));
    assert_eq!((result.success, result.success_count, result.failure_count), (false, 1, 2));
}

#[test]
fn e14_unreached_nodes_leave_no_result_and_the_graph_can_still_succeed() {
    // A cycle behind the start: `x` and `y` wait for each other forever.
    let nodes = [node("start", "x"), node("x", "x"), node("y", "x")];
    let connections = [wire("start", "x"), wire("y", "x"), wire("x", "y")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &connections);
    assert_eq!(ids(&result), ["start"]);
    assert!(result.success);
    assert!(result.skipped_node_ids.is_empty());
    // A node downstream of a failed node is not run, and the graph fails.
    let mut stub = Stub::default();
    stub.on("start", |_| Ok(NodeResult::failure("no")));
    let result = run(&mut stub, &[node("start", "x"), node("next", "x")], &[wire("start", "next")]);
    assert_eq!((ids(&result), result.success), (vec!["start"], false));
}

#[test]
fn e15_result_counts_and_skipped_ids_follow_execution() {
    let mut stub = Stub::default();
    stub.on("bad", |_| Ok(NodeResult::failure("x")));
    let nodes = [node("ok1", "x"), node("bad", "x"), node("ok2", "x"), disabled("off", "x")];
    let result = run(&mut stub, &nodes, &[]);
    assert_eq!(ids(&result), ["ok1", "bad", "ok2"]);
    assert_eq!(
        (result.success, result.total_executed, result.success_count, result.failure_count, result.error.clone()),
        (false, 3, 2, 1, None)
    );
    assert_eq!(result.skipped_node_ids, ["off"]);
}

#[test]
fn e16_the_serializer_defaults_reach_nodes_that_have_no_config() {
    let nodes = [node("groups", "groupedcolumnstotext"), node_with("mods", "allenabledmods", r#"{"includeBaseGame":false}"#), node("t", "tableselectiondropdown")];
    let mut stub = Stub::default();
    run(&mut stub, &nodes, &[]);
    let text = |id: &str| stub.seen.iter().find(|seen| seen.id == id).unwrap().text_value.clone();
    assert_eq!(text("groups"), r#"{"pattern":"{0}: {1}","joinSeparator":"\\n"}"#);
    assert_eq!(text("mods"), r#"{"includeBaseGame":false}"#);
    assert_eq!(text("t"), "");
}

#[test]
fn e17_taint_flows_along_the_live_edges_that_built_the_input() {
    let mut stub = Stub::default();
    // `partial` read a partial file: its default result taint is (input + reads) on data and else.
    stub.on("partial", |call| {
        call.scope.record_partial_file(source("db\\x_tables\\f"));
        Ok(NodeResult::ok(Some(obj([("id", "partial".into())]))))
    });
    let nodes = [node("partial", "x"), node("clean", "x"), node("sink", "x"), node("merge", "mergechanges"), node("after", "x")];
    let connections = [wire("partial", "sink"), wire("partial", "merge"), wire("clean", "merge"), wire("sink", "after")];
    let result = run(&mut stub, &nodes, &connections);
    let taint_of = |id: &str| result.results.iter().find(|(key, _)| key == id).unwrap().1.taint.clone().unwrap();
    assert_eq!(taint_of("partial").data.base, vec![source("db\\x_tables\\f")]);
    assert!(taint_of("clean").data.base.is_empty());
    // A node that does nothing special passes the taint of its input on.
    assert_eq!(taint_of("sink").data.base, vec![source("db\\x_tables\\f")]);
    assert_eq!(taint_of("after").data.base, vec![source("db\\x_tables\\f")]);
    // A merge node gets one taint per non-null input, in input order.
    let seen = stub.seen.iter().find(|seen| seen.id == "merge").unwrap();
    let list = seen.input_taint_list.clone().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].base, vec![source("db\\x_tables\\f")]);
    assert!(list[1].base.is_empty());
    // The last-edge-wins input has a single taint.
    assert!(stub.seen.iter().find(|seen| seen.id == "sink").unwrap().input_taint_single.is_some());
}

#[test]
fn e17_a_dead_edge_does_not_contribute_taint() {
    let mut stub = Stub::default();
    stub.on("src", |call| {
        call.scope.record_partial_file(source("p"));
        let mut result = NodeResult::ok(Some(obj([("id", "src".into())])));
        result.active_output_handles = Some(vec!["a".into()]);
        Ok(result)
    });
    // `join` is fed by the pruned handle `b` (dead) and by `clean`; only the live edge builds its input and its taint.
    let nodes = [node("src", "x"), node("clean", "x"), node("join", "x"), node("other", "x")];
    let connections = [wire("src:b", "join"), wire("clean", "join"), wire("src:a", "other")];
    let result = run(&mut stub, &nodes, &connections);
    let join = stub.seen.iter().find(|seen| seen.id == "join").unwrap();
    assert_eq!(join.input, obj([("id", "clean".into())]));
    assert!(join.input_taint_single.as_ref().unwrap().base.is_empty());
    let join_result = &result.results.iter().find(|(id, _)| id == "join").unwrap().1;
    assert!(join_result.taint.as_ref().unwrap().data.base.is_empty());
    // The live handle carries the taint on.
    let other = stub.seen.iter().find(|seen| seen.id == "other").unwrap();
    assert_eq!(other.input_taint_single.as_ref().unwrap().base, vec![source("p")]);
}

#[test]
fn a_graph_can_be_cancelled_between_nodes() {
    let nodes = [node("a", "x"), node("b", "x")];
    let mut stub = Stub::default();
    let mut ctx = context();
    let calls = std::cell::Cell::new(0);
    let outcome = execute_graph(
        &GraphRun { nodes: &nodes, connections: &[wire("a", "b")], node_configs: None, reset_counters: true },
        &mut ctx,
        &mut stub,
        &|| {
            calls.set(calls.get() + 1);
            calls.get() > 1
        },
    );
    assert_eq!(outcome.unwrap_err(), Cancelled);
    assert_eq!(stub.order(), ["a"]);
}

#[test]
fn duplicate_node_ids_resolve_to_the_last_node_and_run_once() {
    let nodes = [node("a", "first"), node("a", "second")];
    let mut stub = Stub::default();
    let result = run(&mut stub, &nodes, &[]);
    assert_eq!(ids(&result), ["a"]);
}
