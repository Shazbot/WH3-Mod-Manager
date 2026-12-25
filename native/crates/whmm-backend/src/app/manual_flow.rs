use serde::Deserialize;
use serde_json::{Value, json};
use whmm_core::json::Json;
use whmm_core::pack_write::normalize_pack_file_path_key;
use whmm_flows::model::{SerializedConnection, SerializedNode};
use whmm_flows::request::RunRequest;

use super::feature::inputs::RealOps;
use super::folders::{node_join, node_resolve};
use super::{AppApi, games};
use crate::error::CommandError;
use crate::flows::{
    FlowAppDataArgs, FlowModRefArgs, FlowRunContext, FlowsExecuteGraphArgs,
    FlowsInspectOnnxPackArgs, flows_execute_graph, flows_inspect_onnx_pack,
};
use crate::native_patch_templates::{NativePatchTemplatesArgs, native_patches_list_flow_templates};
use crate::packs::{
    PackStageArgs, PackStageOperation, PackWriteCommittedFlowArgs, pack_stage,
    pack_write_committed_flow, read_flow_entries,
};
use crate::vanilla_cache::{
    VanillaCacheKind, VanillaCachesDiscardCorruptArgs, vanilla_caches_discard_corrupt,
};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FlowSource {
    flow_file_name: Option<String>,
    flow_source_pack_path: Option<String>,
    flow_source_pack_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManualGraph {
    nodes: Vec<SerializedNode>,
    connections: Vec<SerializedConnection>,
    #[serde(default)]
    flow_execution: FlowSource,
    mod_load_order: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum FlowPackRequest {
    Order,
    List {
        path: String,
    },
    Catalog,
    Templates {
        path: String,
    },
    Stage {
        path: String,
        name: String,
        text: String,
    },
    Write {
        path: String,
        name: String,
        text: String,
        overwrite: bool,
    },
}

/// The node types that read the vanilla DB cache and pack index, which are built before a run that has one.
const VANILLA_CACHE_NODE_TYPES: &[&str] = &[
    "tableselection",
    "tableselectiondropdown",
    "deduplicate",
    "referencelookup",
    "reversereferencelookup",
    "deepclone",
    "editxmlfile",
    "edittextfile",
    "onnx",
];

fn flow_name(name: &str) -> Result<String, CommandError> {
    let replaced = name.trim().replace('/', "\\");
    let mut name = if replaced.to_ascii_lowercase().starts_with("whmmflows\\") {
        replaced[10..].to_owned()
    } else {
        replaced
    };
    if name.is_empty() || name.starts_with('\\') || name.contains("..") {
        return Err(CommandError::invalid_args("Enter a valid flow name"));
    }
    if !name.to_ascii_lowercase().ends_with(".json") {
        name.push_str(".json");
    }
    Ok(format!("whmmflows\\{name}"))
}

fn mod_ref(value: &Json) -> Option<FlowModRefArgs> {
    Some(FlowModRefArgs {
        name: value.get("name")?.as_str()?.to_owned(),
        path: value.get("path")?.as_str()?.to_owned(),
    })
}

impl AppApi<'_> {
    pub async fn manual_flow_pack(&self, request_json: &str) -> Result<String, CommandError> {
        let request: FlowPackRequest = serde_json::from_str(request_json)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let game = self.current_game_name();
        let pack_game = whmm_core::pack::PackGame::from_id(&game)
            .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
        let ctx = self.backend.standalone_context();
        let registry = self.backend.shared.packs.clone();
        let result = match request {
            FlowPackRequest::Order => {
                let raw = self.state().read(|inner| {
                    let mut fields = whmm_core::json::JsonObject::new();
                    for key in ["loadOrderRules", "modLoadOrderRules", "disabledModLoadOrderRules", "loadOrderRuleDisabledPacks"] {
                        fields.insert(key, inner.fields.get(key).cloned().unwrap_or_else(|| Json::Arr(Vec::new())));
                    }
                    let project = |key| inner.fields.get(key).and_then(Json::as_arr).into_iter().flatten();
                    let mods = project("enabledMods").filter_map(|value| {
                        let pack = mod_ref(value)?;
                        let mut item = whmm_core::json::JsonObject::new();
                        item.insert("name", pack.name.into());
                        item.insert("path", pack.path.into());
                        if let Some(order) = value.get("loadOrder") { item.insert("loadOrder", order.clone()); }
                        Some(Json::Obj(item))
                    }).collect();
                    fields.insert("enabledMods", Json::Arr(mods));
                    let names = project("allMods").filter_map(|value| value.get("name").cloned()).collect();
                    fields.insert("presentPackNames", Json::Arr(names));
                    Json::Obj(fields).to_json_string()
                });
                return Ok(raw);
            }
            FlowPackRequest::List { path } => self.backend.spawn_cpu(move || {
                // A pack that is not on disk lists only its staged flows (empty when none), as before the port.
                let read_disk = path.starts_with("memory://") || std::path::Path::new(&path).is_file();
                let flows: Vec<_> = read_flow_entries(&registry, &path, pack_game, read_disk, true)?.into_iter()
                    .map(|(name, content)| json!({ "name": name, "content": content.unwrap_or_default() })).collect();
                Ok::<_, CommandError>(json!({"success": true, "flowFiles": flows}))
            }).await??,
            FlowPackRequest::Catalog => {
                let (all, enabled) = self.state().read(|inner| {
                    let mods = |key| inner.fields.get(key).and_then(Json::as_arr).cloned().unwrap_or_default();
                    (mods("allMods"), mods("enabledMods"))
                });
                self.backend.spawn_cpu(move || {
                    let enabled: std::collections::HashSet<_> = enabled.iter().filter_map(mod_ref).map(|item| node_resolve(&item.path)).collect();
                    let mut seen = std::collections::HashSet::new();
                    let mut packs = Vec::new();
                    for item in all {
                        if item.get("isDeleted").is_some_and(Json::is_truthy) { continue; }
                        let Some(pack) = mod_ref(&item).filter(|pack| !pack.path.is_empty()) else { continue; };
                        let resolved = node_resolve(&pack.path);
                        if !seen.insert(resolved.clone()) { continue; }
                        let is_enabled = if enabled.is_empty() { item.get("isEnabled").is_some_and(Json::is_truthy) } else { enabled.contains(&resolved) };
                        let has_flows = match read_flow_entries(&registry, &pack.path, pack_game, is_enabled, false) {
                            Ok(entries) => !entries.is_empty(),
                            Err(error) => { log::warn!("Failed to inspect pack {} for flows: {}", pack.path, error.message); false }
                        };
                        let mut entry = json!({"path": pack.path, "name": pack.name, "isEnabled": is_enabled, "hasFlows": has_flows});
                        if let Some(name) = item.get("humanName").and_then(Json::as_str) { entry["humanName"] = name.into(); }
                        if let Some(is_in_data) = item.get("isInData") { entry["isInData"] = is_in_data.is_truthy().into(); }
                        packs.push(entry);
                    }
                    json!({"success": true, "packs": packs})
                }).await?
            }
            FlowPackRequest::Templates { path } => native_patches_list_flow_templates(ctx, NativePatchTemplatesArgs { pack_path: path, game }).await?.result,
            FlowPackRequest::Stage { path, name, text } => {
                let name = flow_name(&name)?;
                let key = normalize_pack_file_path_key(&name);
                let lookup = path.clone();
                let stored = self.backend.spawn_cpu(move || {
                    read_flow_entries(&registry, &lookup, pack_game, false, false).map(|entries| entries.into_iter().find(|(name, _)| normalize_pack_file_path_key(name) == key).map(|(name, _)| name))
                }).await??.unwrap_or(name);
                let staging = pack_stage(ctx, PackStageArgs { path, game, schema_path: None, rebase_source: false,
                    operations: vec![PackStageOperation::UpsertText { name: stored.clone(), text }] }).await?;
                json!({"success": true, "filePath": stored, "staging": staging})
            }
            FlowPackRequest::Write { path, name, text, overwrite } => {
                if path.is_empty() { return Err(CommandError::invalid_args("No target pack selected")); }
                let path = if path.to_ascii_lowercase().ends_with(".pack") { path } else { format!("{path}.pack") };
                let name = flow_name(&name)?;
                if let Some(parent) = std::path::Path::new(&path).parent().filter(|parent| !parent.as_os_str().is_empty()) {
                    let parent = parent.to_path_buf();
                    self.backend.spawn_cpu(move || std::fs::create_dir_all(parent)).await?
                        .map_err(|error| CommandError::internal(error.to_string()))?;
                }
                let written = pack_write_committed_flow(ctx.clone(), PackWriteCommittedFlowArgs { path: path.clone(), game: game.clone(), name, text: text.clone(), overwrite_existing: overwrite }).await?;
                if written.already_exists {
                    json!({"success": false, "alreadyExists": true, "packPath": path, "flowName": written.flow_name})
                } else {
                    self.state().note_programmatic_pack_write(&path);
                    self.state().forget_written_pack(&path).await;
                    let staging = pack_stage(ctx, PackStageArgs { path: path.clone(), game, schema_path: None, rebase_source: true,
                        operations: vec![PackStageOperation::UpsertText { name: written.flow_name.clone(), text }] }).await?;
                    self.state().sink.emit_window(crate::events::WindowTarget::All, "viewerPackChangedOnDisk", json!(path).to_string());
                    json!({"success": true, "packPath": path, "flowName": written.flow_name, "staging": staging})
                }
            }
        };
        Ok(result.to_string())
    }

    pub async fn execute_manual_flow(
        &self,
        request_json: &str,
        utc_offset_minutes: f64,
        onnx_runtime_path: Option<String>,
    ) -> Result<String, CommandError> {
        let _collect = crate::backend::CollectAfter;
        let request: ManualGraph = serde_json::from_str(request_json)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let state = self.state();
        let cache_generation = self.cache_generation();
        let (index, schema_path, game_path, mods_folder, enabled, all, modders_prefix) = state
            .read(|inner| {
                let index = state
                    .index_request_of(inner)
                    .map_err(CommandError::internal)?;
                let facts = inner
                    .facts
                    .as_ref()
                    .ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
                let schema_name = games::schema_file_name(&index.game)
                    .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
                let folders = inner
                    .fields
                    .get("gamesToGameFolderPaths")
                    .and_then(|folders| folders.get(&index.game));
                let folder = |key| {
                    folders
                        .and_then(|folders| folders.get(key))
                        .and_then(Json::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let mods = |key| {
                    inner
                        .fields
                        .get(key)
                        .and_then(Json::as_arr)
                        .cloned()
                        .unwrap_or_default()
                };
                let modders_prefix = inner
                    .fields
                    .get("moddersPrefix")
                    .and_then(Json::as_str)
                    .unwrap_or_default()
                    .to_owned();
                Ok::<_, CommandError>((
                    index,
                    node_join(&[&facts.schema_dir, schema_name]),
                    folder("gamePath"),
                    folder("contentFolder"),
                    mods("enabledMods"),
                    mods("allMods"),
                    modders_prefix,
                ))
            })?;
        let game = index.game.clone();
        let data_folder = index.data_folder.clone().unwrap_or_default();
        let user_data = index.user_data_path.clone();
        let uses = |types: &[&str]| {
            request
                .nodes
                .iter()
                .any(|node| types.contains(&node.node_type.as_str()))
        };
        let uses_onnx = uses(&["onnx"]);
        let includes_default_versions = uses(&["generaterows", "generaterowsschema", "onnx"]);
        let includes_deep_clone = uses(&["deepclone"]);
        let native_patch_packs = if uses_onnx || uses(&["nativepatch"]) {
            let viewer = state
                .viewer
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            viewer
                .0
                .open_pack_paths
                .iter()
                .map(|path| FlowModRefArgs {
                    name: path.rsplit(['/', '\\']).next().unwrap_or(path).to_owned(),
                    path: path.clone(),
                })
                .chain(
                    all.iter()
                        .filter(|value| !value.get("isDeleted").is_some_and(Json::is_truthy))
                        .filter_map(mod_ref),
                )
                .filter(|pack| !pack.path.is_empty())
                .collect()
        } else {
            Vec::new()
        };
        let ctx = self.backend.standalone_context();
        let (db_cache, pack_index) = if uses(VANILLA_CACHE_NODE_TYPES) {
            let ops = RealOps {
                backend: self.backend.clone(),
                token: Some(ctx.cancel_token()),
            };
            let (db, _) = state
                .ensure_db_cache(&ops, &game, &data_folder, &schema_path, &user_data)
                .await?;
            let index = self.resolve_vanilla_index(&index, true).await.arg;
            (db, index)
        } else {
            (None, None)
        };
        if self.cache_generation() != cache_generation || self.current_game_name() != game {
            return Err(CommandError::invalid_args(
                "The game changed while preparing the manual flow request.",
            ));
        }
        let run = RunRequest {
            nodes: request.nodes,
            connections: request.connections,
            node_configs: None,
            reset_counters: true,
            fresh_context: true,
            prepare: None,
            flow_file_name: request.flow_execution.flow_file_name,
            flow_source_pack_path: request.flow_execution.flow_source_pack_path,
            flow_source_pack_name: request.flow_execution.flow_source_pack_name,
        };
        let enabled_paths: std::collections::HashSet<_> = enabled
            .iter()
            .filter_map(|mod_| mod_.get("path").and_then(Json::as_str))
            .collect();
        let mod_load_order = request
            .mod_load_order
            .filter(|paths| {
                paths
                    .iter()
                    .map(String::as_str)
                    .collect::<std::collections::HashSet<_>>()
                    == enabled_paths
            })
            .unwrap_or_else(|| {
                state.sort_by_name_and_load_order(enabled.clone())
                    .iter()
                    .filter_map(mod_ref)
                    .map(|pack| pack.path)
                    .collect()
            });
        let args = FlowsExecuteGraphArgs {
            context: FlowRunContext::Manual,
            game_path,
            data_folder,
            mods_folder,
            app_data: FlowAppDataArgs {
                current_game: game.clone(),
                enabled_mods: enabled.iter().filter_map(mod_ref).collect(),
                all_mods: all.iter().filter_map(mod_ref).collect(),
                all_vanilla_pack_names: index.pack_names,
                modders_prefix,
            },
            schema_path: Some(schema_path),
            user_data_path: Some(user_data),
            include_default_table_versions: includes_default_versions,
            include_deep_clone_references: includes_deep_clone,
            mod_load_order: Some(mod_load_order),
            native_patch_packs,
            deterministic: None,
            runs: vec![run],
            vanilla_db_cache_path: db_cache.clone(),
            vanilla_pack_index: pack_index,
            onnx_runtime_path: onnx_runtime_path.filter(|_| uses_onnx),
            utc_offset_minutes: Some(utc_offset_minutes),
            include_node_data: None,
            node_data_ids: None,
        };
        let mut response = flows_execute_graph(ctx.clone(), args).await?;
        if let Some(path) = db_cache.filter(|_| {
            response.vanilla_db_cache_corrupt && self.cache_generation() == cache_generation
        }) {
            vanilla_caches_discard_corrupt(
                ctx,
                VanillaCachesDiscardCorruptArgs {
                    kind: VanillaCacheKind::Db,
                    path,
                    game,
                    reason: response
                        .vanilla_db_cache_corrupt_reason
                        .unwrap_or_else(|| "corrupt".to_owned()),
                },
            )
            .await?;
        }
        let run = response
            .runs
            .pop()
            .ok_or_else(|| CommandError::internal("Manual flow returned no run result"))?;
        let execution_results: Vec<_> = run
            .execution_order
            .iter()
            .filter_map(|id| {
                let node = run.nodes.get(id)?;
                let mut answer = json!({ "success": node.success });
                if let Some(error) = &node.error {
                    answer["error"] = error.clone().into();
                }
                if let Some(warnings) = &node.warnings {
                    answer["warnings"] = json!(warnings);
                }
                Some((id, answer))
            })
            .collect();
        let mut result = json!({"success": run.success, "executionResults": execution_results, "totalExecuted": run.total_executed,
            "successCount": run.success_count, "failureCount": run.failure_count, "skippedNodeIds": run.skipped_node_ids});
        if let Some(error) = run.error {
            result["error"] = error.into();
        }
        Ok(json!({ "result": result, "opens": run.opens }).to_string())
    }

    pub async fn inspect_manual_flow_onnx(
        &self,
        request_json: &str,
        runtime_path: Option<String>,
    ) -> Result<String, CommandError> {
        let mut request: Value = serde_json::from_str(request_json)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let fields = request
            .as_object_mut()
            .ok_or_else(|| CommandError::invalid_args("Expected an ONNX inspection request"))?;
        self.state().read(|inner| {
            let index = self
                .state()
                .index_request_of(inner)
                .map_err(CommandError::internal)?;
            let facts = inner
                .facts
                .as_ref()
                .ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
            let schema = games::schema_file_name(&index.game)
                .ok_or_else(|| CommandError::invalid_args("Unsupported game"))?;
            fields.insert("game".into(), index.game.into());
            fields.insert(
                "dataFolder".into(),
                index.data_folder.unwrap_or_default().into(),
            );
            fields.insert(
                "schemaPath".into(),
                node_join(&[&facts.schema_dir, schema]).into(),
            );
            fields.insert("userDataPath".into(), index.user_data_path.into());
            fields.insert("runtimePath".into(), runtime_path.into());
            Ok::<_, CommandError>(())
        })?;
        let args: FlowsInspectOnnxPackArgs = serde_json::from_value(request)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        let result = flows_inspect_onnx_pack(self.backend.standalone_context(), args).await?;
        Ok(result.0.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Backend, events::NullSink, s24_test_support::TempRoot};

    #[test]
    fn the_node_types_that_need_the_vanilla_caches_are_all_run_by_rust() {
        let mut types = VANILLA_CACHE_NODE_TYPES.to_vec();
        types.sort_unstable();
        assert_eq!(
            types,
            ["deduplicate", "deepclone", "edittextfile", "editxmlfile", "onnx", "referencelookup", "reversereferencelookup", "tableselection", "tableselectiondropdown"]
        );
        for node_type in types {
            assert!(whmm_flows::COVERED_NODE_TYPES.contains(&node_type), "{node_type}");
        }
    }

    /// `test/flowsNative.node.test.ts`: the result the renderer gets has one entry per node in execution order, the
    /// files to open beside it, and the graph error of an empty run.
    #[tokio::test]
    async fn a_manual_flow_answers_with_the_slim_result_in_execution_order() {
        let temp = TempRoot::new("flow-manual-slim");
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let Json::Obj(fields) = Json::parse(r#"{"currentGame":"wh3"}"#).unwrap() else { unreachable!() };
        app.state().test_boot(temp.join("user").to_str().unwrap(), &fields).unwrap();
        // The repository schema, as the app ships it.
        app.state().lock().facts.as_mut().unwrap().schema_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema").to_string_lossy().into_owned();
        let run = async |nodes: Value| -> Value {
            let request = json!({"nodes": nodes, "connections": []});
            let raw = app.execute_manual_flow(&request.to_string(), 0.0, None).await.unwrap();
            serde_json::from_str(&raw).unwrap()
        };

        let empty = run(json!([])).await;
        assert_eq!(empty["opens"], json!([]));
        assert_eq!(
            empty["result"],
            json!({"success": false, "executionResults": [], "totalExecuted": 0, "successCount": 0, "failureCount": 0,
                "skippedNodeIds": [], "error": "No starting nodes found in the graph"})
        );

        let node = |id: &str| json!({"id": id, "type": "packedfiles", "data": {"label": id, "type": "packedfiles"}});
        let answer = run(json!([node("b"), node("a")])).await;
        let result = &answer["result"];
        let order: Vec<&str> = result["executionResults"].as_array().unwrap().iter().map(|entry| entry[0].as_str().unwrap()).collect();
        assert_eq!(order, ["b", "a"], "{result}");
        assert_eq!(result["totalExecuted"], 2);
        for entry in result["executionResults"].as_array().unwrap() {
            assert!(entry[1].as_object().unwrap().keys().all(|key| ["success", "error", "warnings"].contains(&key.as_str())), "{entry}");
        }
    }

    #[tokio::test]
    async fn listing_a_missing_pack_succeeds_with_no_flows() {
        let temp = TempRoot::new("flow-pack-missing");
        let backend = Backend::new("test", Arc::new(NullSink));
        let request = json!({"action": "list", "path": temp.join("missing.pack")});
        let raw = backend.app().manual_flow_pack(&request.to_string()).await.unwrap();
        let answer: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(answer, json!({"success": true, "flowFiles": []}));
    }

    #[tokio::test]
    async fn staged_flow_survives_direct_write_and_refused_overwrite() {
        let temp = TempRoot::new("flow-pack-app");
        let path = temp.join("flows.pack");
        let backend = Backend::new("test", Arc::new(NullSink));
        let app = backend.app();
        let call = async |request: Value| -> Value {
            let raw = app.manual_flow_pack(&request.to_string()).await.unwrap();
            serde_json::from_str(&raw).unwrap()
        };
        let write = |name, text| json!({"action": "write", "path": path, "name": name, "text": text, "overwrite": false});
        assert_eq!(call(write("Existing", "first")).await["success"], true);
        let staged = call(json!({"action": "stage", "path": path, "name": "pending", "text": "staged"})).await;
        assert_eq!(staged["filePath"], "whmmflows\\pending.json");
        let before = std::fs::read(&path).unwrap();
        assert_eq!(call(write("existing.json", "refused")).await["alreadyExists"], true);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(call(write("committed", "written")).await["success"], true);
        let flows = call(json!({"action": "list", "path": path})).await;
        assert!(flows["flowFiles"].as_array().unwrap().contains(&json!({"name": "whmmflows\\pending.json", "content": "staged"})));
    }
}
