//! Flow commands (S7): `flows_execute_graph` runs a node graph on the Rust flow engine (`whmm-flows`) and
//! `flows_covered_node_types` lists the node types that engine runs. Both are main-only (`src/backend/main.ts`).
//!
//! The graph, node data, schemas and configs are free-form JSON (`unknown` in the bindings); the typed adapter is
//! `src/utility/flowsNative.ts`. A graph with a node type the engine does not cover is refused with
//! `UNSUPPORTED_NODE_TYPES` before anything runs (there is no TypeScript fallback with the addon on).
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta_typescript::Unknown;
use whmm_flows::context::{AppData, ModRef, RunKind};
use whmm_flows::determinism::DeterminismSpec;
use whmm_flows::request::{execute_request, ExecuteGraphRequest, FlowsError, RunRequest, RunResult, UNSUPPORTED_NODE_TYPES};
use whmm_flows::{EngineNodes, COVERED_NODE_TYPES};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;
use crate::vanilla_pack_cache::VanillaPackIndexArg;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum FlowRunContext {
    /// The editor's Run.
    Manual,
    /// A game launch.
    Launch,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowModRefArgs {
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowAppDataArgs {
    pub current_game: String,
    pub enabled_mods: Vec<FlowModRefArgs>,
    pub all_mods: Vec<FlowModRefArgs>,
    pub all_vanilla_pack_names: Vec<String>,
    pub modders_prefix: String,
}

/// The pinned clock and random stream (tests). Without it a run uses the real clock and a clock-seeded stream.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowDeterminismArgs {
    /// `Date.now()` and `new Date()` during the run, UTC (`2026-12-04T10:05:33.000Z`).
    pub now_iso: String,
    /// mulberry32 seed.
    pub random_seed: f64,
    /// The process timezone.
    pub time_zone: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsExecuteGraphArgs {
    pub context: FlowRunContext,
    pub game_path: String,
    pub data_folder: String,
    pub mods_folder: String,
    pub app_data: FlowAppDataArgs,
    /// Path to the bundled schema for `appData.currentGame`; Rust materializes the flow schema and reference maps.
    #[serde(default)]
    #[specta(optional)]
    pub schema_path: Option<String>,
    /// User data directory for the compatible default table versions cache.
    #[serde(default)]
    #[specta(optional)]
    pub user_data_path: Option<String>,
    /// Manual graphs load defaults only when a schema-version node is present. Launch always includes them in v17 keys.
    #[serde(default)]
    pub include_default_table_versions: bool,
    /// Materialize Deep Clone references only for requests that need them.
    #[serde(default)]
    pub include_deep_clone_references: bool,
    /// `sortByNameAndLoadOrder(appData.enabledMods)` as paths, lowest priority first.
    #[serde(default)]
    #[specta(optional)]
    pub mod_load_order: Option<Vec<String>>,
    /// The packs a selected Native Patch template pack is looked up in.
    #[serde(default)]
    pub native_patch_packs: Vec<FlowModRefArgs>,
    #[serde(default)]
    #[specta(optional)]
    pub deterministic: Option<FlowDeterminismArgs>,
    /// One entry per flow run: `{ nodes, connections, nodeConfigs?, resetCounters?, freshContext?, prepare?,
    /// flowFileName?, flowSourcePackPath?, flowSourcePackName? }` (`RunRequest` in `whmm-flows`).
    #[specta(type = Vec<Unknown>)]
    pub runs: Vec<RunRequest>,
    /// The vanilla DB cache file TS ensured (`getVanillaDbCacheReader`); absent: tables are read from the packs.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
    /// TS-confirmed WVPI and identity; absent or a null path falls back to vanilla pack files.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_pack_index: Option<VanillaPackIndexArg>,
    /// The absolute path of the ONNX Runtime library `onnxruntime-node` ships, for a graph with an ONNX node.
    #[serde(default)]
    #[specta(optional)]
    pub onnx_runtime_path: Option<String>,
    /// `-new Date(now).getTimezoneOffset()`: local time minus UTC in minutes at the run's "now".
    #[serde(default)]
    #[specta(optional)]
    pub utc_offset_minutes: Option<f64>,
    /// Test only: every node's `data`, `elseData`, `multiOutputs` and `activeOutputHandles` come back too.
    #[serde(default)]
    #[specta(optional)]
    pub include_node_data: Option<bool>,
    /// Test only: with `includeNodeData`, the ids of the nodes whose data comes back (all when absent).
    #[serde(default)]
    #[specta(optional)]
    pub node_data_ids: Option<Vec<String>>,
}

impl FlowsExecuteGraphArgs {
    fn into_request(self) -> Result<ExecuteGraphRequest, CommandError> {
        let is_launch = matches!(self.context, FlowRunContext::Launch);
        let schema_data = crate::schema_cache::prepare_flow_schema_data(
            &self.app_data.current_game,
            self.schema_path.as_deref(),
            &self.data_folder,
            self.user_data_path.as_deref(),
            self.include_default_table_versions || is_launch,
            self.include_deep_clone_references || is_launch,
            is_launch,
        )?;
        let mods = |list: Vec<FlowModRefArgs>| list.into_iter().map(|item| ModRef { name: item.name, path: item.path }).collect();
        Ok(ExecuteGraphRequest {
            context: match self.context {
                FlowRunContext::Manual => RunKind::Manual,
                FlowRunContext::Launch => RunKind::Launch,
            },
            game_path: self.game_path,
            data_folder: self.data_folder,
            mods_folder: self.mods_folder,
            app_data: AppData {
                current_game: self.app_data.current_game,
                enabled_mods: mods(self.app_data.enabled_mods),
                all_mods: mods(self.app_data.all_mods),
                all_vanilla_pack_names: self.app_data.all_vanilla_pack_names,
                modders_prefix: self.app_data.modders_prefix,
            },
            schemas: schema_data.schemas,
            default_table_versions: schema_data.default_table_versions,
            mod_load_order: self.mod_load_order,
            native_patch_packs: mods(self.native_patch_packs),
            deep_clone_references: schema_data.deep_clone_references,
            deterministic: self.deterministic.map(|spec| DeterminismSpec {
                now_iso: spec.now_iso,
                random_seed: spec.random_seed,
                time_zone: spec.time_zone,
            }),
            runs: self.runs,
            utc_offset_minutes: self.utc_offset_minutes.unwrap_or(0.0),
            vanilla_db_cache_path: self.vanilla_db_cache_path,
            vanilla_pack_index: self.vanilla_pack_index.map(|arg| whmm_flows::context::VanillaPackIndexArg {
                identity: arg.identity.to_identity(),
                path: arg.path,
            }),
            onnx_runtime_path: self.onnx_runtime_path,
            include_node_data: self.include_node_data.unwrap_or(false),
            node_data_ids: self.node_data_ids,
        })
    }
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsExecuteGraphResult {
    /// Always `"rust"`: the parity harness fails a run whose response lacks it (no silent routing).
    pub engine: String,
    /// One `FlowRunResult` per run (`test/helpers/flowParity/types.ts`).
    #[specta(type = Vec<Unknown>)]
    pub runs: Vec<RunResult>,
    /// A block of the vanilla DB cache failed its checksum while reading. Rust dropped its reader for the rest of the
    /// request and read the packs; the caller runs TS's discard of the cache (close, delete, count the failure).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[specta(optional)]
    pub vanilla_db_cache_corrupt: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub vanilla_db_cache_corrupt_reason: Option<String>,
}

/// Runs the graphs of the request on the Rust flow engine. Rejects with `UNSUPPORTED_NODE_TYPES` (the message lists the
/// types) when a node type is not covered, `CANCELLED` when the request id was cancelled between two nodes.
#[specta::specta]
pub async fn flows_execute_graph(ctx: CommandContext, args: FlowsExecuteGraphArgs) -> Result<FlowsExecuteGraphResult, CommandError> {
    let request = ctx
        .backend()
        .spawn_cpu(move || args.into_request())
        .await??;
    let cancel = ctx.clone();
    let outcome = ctx
        .backend()
        .spawn_cpu(move || execute_request(request, COVERED_NODE_TYPES, &mut EngineNodes, &|| cancel.is_cancelled()))
        .await?;
    match outcome {
        Ok(response) => Ok(FlowsExecuteGraphResult {
            engine: response.engine.to_string(),
            runs: response.runs,
            vanilla_db_cache_corrupt: response.vanilla_db_cache_corrupt,
            vanilla_db_cache_corrupt_reason: response.vanilla_db_cache_corrupt_reason,
        }),
        Err(FlowsError::UnsupportedNodeTypes(types)) => Err(unsupported_node_types(&types)),
        Err(FlowsError::Invalid(message)) => Err(CommandError::invalid_args(message)),
        Err(FlowsError::Cancelled) => Err(CommandError::cancelled()),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsCoveredNodeTypesArgs {}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsCoveredNodeTypes {
    pub node_types: Vec<String>,
}

/// The refusal of a graph with a node type the engine does not know (manual and launch share the text).
fn unsupported_node_types(types: &[String]) -> CommandError {
    CommandError::new(UNSUPPORTED_NODE_TYPES, format!("The Rust flow engine does not run these node types: {}", types.join(", ")))
}

/// The node types `flows_execute_graph` runs (`RUST_FLOW_NODE_TYPES` in `test/helpers/flowParity/coveredNodeTypes.ts` must equal this list).
#[specta::specta]
pub async fn flows_covered_node_types(_ctx: CommandContext, _args: FlowsCoveredNodeTypesArgs) -> Result<FlowsCoveredNodeTypes, CommandError> {
    Ok(FlowsCoveredNodeTypes { node_types: COVERED_NODE_TYPES.iter().map(|name| (*name).to_string()).collect() })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsOnnxProbeArgs {
    /// The absolute path of the `onnxruntime.dll` `onnxruntime-node` ships.
    pub runtime_path: String,
    /// A one-input, one-output float32 model.
    pub model: Vec<u8>,
    pub shape: Vec<f64>,
    pub input: Vec<f64>,
    pub intra_op_num_threads: Option<f64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsOnnxProbeResult {
    /// The output as raw `f32` bits.
    pub output_bits: Vec<f64>,
    pub output_shape: Vec<f64>,
}

/// Runs a tiny model on the ONNX Runtime the adapter points at (S7-5): the coexistence and packaging probe of the ONNX node.
#[specta::specta]
pub async fn flows_onnx_probe(_ctx: CommandContext, args: FlowsOnnxProbeArgs) -> Result<FlowsOnnxProbeResult, CommandError> {
    let shape: Vec<i64> = args.shape.iter().map(|dimension| *dimension as i64).collect();
    let input: Vec<f32> = args.input.iter().map(|value| *value as f32).collect();
    let result = whmm_flows::onnx_runtime::probe(&args.runtime_path, &args.model, &shape, &input, args.intra_op_num_threads)
        .map_err(|message| CommandError::new("ONNX_RUNTIME", message))?;
    Ok(FlowsOnnxProbeResult { output_bits: result.output_bits.iter().map(|bits| f64::from(*bits)).collect(), output_shape: result.output_shape.iter().map(|dimension| *dimension as f64).collect() })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsInspectOnnxPackArgs {
    pub pack_path: String,
    pub game: String,
    pub data_folder: String,
    pub schema_path: String,
    pub user_data_path: Option<String>,
    pub mode: String,
    pub root_table_name: String,
    #[specta(optional)]
    pub models_directory: Option<String>,
    #[specta(optional)]
    pub models_manifest_path: Option<String>,
    #[specta(optional)]
    pub preprocessor_manifest_path: Option<String>,
    #[specta(optional)]
    pub preprocessor_model_path: Option<String>,
    #[specta(optional)]
    pub standalone_model_path: Option<String>,
    #[specta(optional)]
    pub runtime_path: Option<String>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(transparent)]
pub struct FlowsInspectOnnxPackResult(#[specta(type = Unknown)] pub serde_json::Value);

/// Reads ONNX metadata and derives the flow editor's binding options without executing the model.
#[specta::specta]
pub async fn flows_inspect_onnx_pack(ctx: CommandContext, args: FlowsInspectOnnxPackArgs) -> Result<FlowsInspectOnnxPackResult, CommandError> {
    use whmm_flows::nodes::onnx_flow::{BundlePaths, Schema};
    use whmm_flows::nodes::onnx_inspect::{inspect_pack, InspectMode};

    let result = ctx
        .backend()
        .spawn_cpu(move || {
            fn nonempty(value: Option<String>, fallback: &str) -> String {
                value
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| fallback.to_string())
            }

            let schema_data = crate::schema_cache::prepare_flow_schema_data(
                &args.game,
                Some(&args.schema_path),
                &args.data_folder,
                args.user_data_path.as_deref(),
                true,
                false,
                false,
            )
            .map_err(|error| error.to_string())?;
            let schema = Schema::build(&schema_data.schemas, &schema_data.default_table_versions);
            let root = nonempty(Some(args.root_table_name), "main_units_tables");
            let paths;
            let mode = if args.mode == "standalone" {
                InspectMode::Standalone {
                    model_path: args.standalone_model_path.as_deref().unwrap_or(""),
                    runtime_path: args.runtime_path.as_deref(),
                }
            } else {
                paths = BundlePaths {
                    models_directory: nonempty(args.models_directory, "onnx_models"),
                    models_manifest_path: nonempty(
                        args.models_manifest_path,
                        "onnx_models/models.json",
                    ),
                    preprocessor_manifest_path: nonempty(
                        args.preprocessor_manifest_path,
                        "onnx_models/preprocessor.json",
                    ),
                    preprocessor_model_path: nonempty(
                        args.preprocessor_model_path,
                        "onnx_models/preprocessor.onnx",
                    ),
                };
                InspectMode::Bundle(&paths)
            };
            inspect_pack(&args.pack_path, &args.game, &schema, &root, mode)
        })
        .await?;
    result
        .map(FlowsInspectOnnxPackResult)
        .map_err(|message| CommandError::new("ONNX_INSPECTION", message))
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsRunLaunchArgs {
    pub environment: FlowsExecuteGraphArgs,
    pub mods: Vec<FlowModRefArgs>,
    #[serde(default)]
    #[specta(type = Unknown)]
    pub launch: whmm_flows::launch::LaunchOptions,
    #[serde(default)]
    #[specta(type = Unknown)]
    pub test_failures: whmm_flows::launch::LaunchTestFailures,
    #[serde(default)]
    #[specta(optional)]
    pub native_patch_contributions_as_handle: bool,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsRunLaunchResult {
    pub engine: String,
    #[specta(type = Unknown)]
    pub launch: whmm_flows::launch::LaunchResult,
    #[specta(type = Vec<Unknown>)]
    pub native_patch_contributions: Vec<whmm_flows::launch::NativePatchContribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub native_patch_contributions_handle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub native_patch_contribution_metadata: Option<Vec<NativePatchContributionMetadata>>,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchContributionMetadata {
    pub source_pack_path: String,
    pub source_mod_name: String,
    pub file_name: String,
    pub byte_length: u32,
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsLaunchProgress {
    pub request_id: Option<String>,
    pub mod_name: Option<String>,
    pub message: Option<String>,
    pub completed: u32,
    pub total: u32,
}

impl crate::events::BackendEvent for FlowsLaunchProgress {
    const NAME: &'static str = "flows_launch_progress";
}

/// Runs the flow section of a launch, with the version 17 cache when supplied.
#[specta::specta]
pub async fn flows_run_launch(ctx: CommandContext, args: FlowsRunLaunchArgs) -> Result<FlowsRunLaunchResult, CommandError> {
    let progress_ctx = ctx.clone();
    run_launch_flows(
        ctx,
        args,
        Arc::new(move |progress: FlowsLaunchProgress| progress_ctx.emit(&progress)),
    )
    .await
}

/// `flows_run_launch` with the progress handed to `on_progress` (called on a worker thread) instead of emitted.
pub(crate) async fn run_launch_flows(
    ctx: CommandContext,
    args: FlowsRunLaunchArgs,
    on_progress: Arc<dyn Fn(FlowsLaunchProgress) + Send + Sync>,
) -> Result<FlowsRunLaunchResult, CommandError> {
    let FlowsRunLaunchArgs {
        environment,
        mods,
        launch,
        test_failures,
        native_patch_contributions_as_handle,
    } = args;
    let flow_ctx = ctx
        .backend()
        .spawn_cpu(move || {
            environment
                .into_request()?
                .into_context()
                .map_err(|error| match error {
                    FlowsError::Invalid(message) => CommandError::invalid_args(message),
                    _ => CommandError::internal("Could not build the flow launch context"),
                })
        })
        .await??;
    let mods: Vec<_> = mods.into_iter().map(|item| ModRef { name: item.name, path: item.path }).collect();
    let task_ctx = ctx.clone();
    let as_handle = native_patch_contributions_as_handle;
    let outcome = ctx
        .backend()
        .spawn_cpu(move || {
            whmm_flows::launch::run_launch(
                flow_ctx,
                &mods,
                launch,
                &test_failures,
                &|| task_ctx.is_cancelled(),
                |message, name, completed, total| {
                    on_progress(FlowsLaunchProgress {
                        request_id: task_ctx.request_id().map(str::to_owned),
                        mod_name: name.map(str::to_owned),
                        message: message.map(str::to_owned),
                        completed: completed as u32,
                        total: total as u32,
                    })
                },
            )
        })
        .await?;
    match outcome {
        Ok((launch, mut native_patch_contributions)) => {
            let mut handle = None;
            let metadata = as_handle.then(|| {
                let metadata = native_patch_contributions.iter().map(|item| NativePatchContributionMetadata {
                    source_pack_path: item.source_pack_path.clone(),
                    source_mod_name: item.source_mod_name.clone(),
                    file_name: item.file_name.clone(),
                    byte_length: item.bytes.len() as u32,
                }).collect();
                if !native_patch_contributions.is_empty() {
                    let contributions = std::mem::take(&mut native_patch_contributions).into_iter().map(|item| {
                        whmm_native_patches::flow_merge::RuntimeContribution {
                            source_pack_path: item.source_pack_path,
                            source_mod_name: item.source_mod_name,
                            file_name: item.file_name,
                            bytes: item.bytes,
                        }
                    }).collect();
                    handle = Some(crate::native_patch_handles::store_contributions(contributions));
                }
                metadata
            });
            Ok(FlowsRunLaunchResult {
                engine: "rust".to_owned(),
                launch,
                native_patch_contributions,
                native_patch_contributions_handle: handle,
                native_patch_contribution_metadata: metadata,
            })
        }
        Err(FlowsError::Cancelled) => Err(CommandError::cancelled()),
        Err(FlowsError::Invalid(message)) => Err(CommandError::invalid_args(message)),
        Err(FlowsError::UnsupportedNodeTypes(types)) => Err(unsupported_node_types(&types)),
    }
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FlowsInvalidateLaunchCacheArgs {
    pub user_data_path: String,
    pub game: String,
}

/// Drops one game's cached flow outputs from the stored cache index.
#[specta::specta]
pub async fn flows_invalidate_launch_cache(ctx: CommandContext, args: FlowsInvalidateLaunchCacheArgs) -> Result<bool, CommandError> {
    let path = std::path::PathBuf::from(args.user_data_path);
    if !path.is_absolute() {
        return Err(CommandError::invalid_args("Expected an absolute user data directory"));
    }
    ctx.backend()
        .spawn_cpu(move || whmm_flows::launch::invalidate_launch_cache(&path, &args.game))
        .await?
        .map_err(|message| CommandError::new("FLOW_CACHE_INVALIDATION", message))
}

pub fn commands() -> Vec<Command> {
    collect_commands![flows_execute_graph, flows_covered_node_types, flows_onnx_probe, flows_inspect_onnx_pack, flows_run_launch, flows_invalidate_launch_cache]
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Backend, NullSink};

    fn backend() -> Backend {
        Backend::new("test", Arc::new(NullSink))
    }

    const BASE: &str = r#""context":"manual","gamePath":"G","dataFolder":"G/data","modsFolder":"M",
        "appData":{"currentGame":"wh3","enabledMods":[{"name":"a.pack","path":"M/a.pack"}],"allMods":[],"allVanillaPackNames":[],"moddersPrefix":""}"#;

    #[test]
    fn commands_are_registered() {
        let names: Vec<&str> = commands().iter().map(|command| command.name).collect();
        assert_eq!(names, ["flows_execute_graph", "flows_covered_node_types", "flows_onnx_probe", "flows_inspect_onnx_pack", "flows_run_launch", "flows_invalidate_launch_cache"]);
    }

    #[tokio::test]
    async fn an_empty_graph_runs_on_rust_and_reports_the_missing_start() {
        let args = format!(r#"{{{BASE},"schemas":{{}},"runs":[{{"nodes":[],"connections":[]}}]}}"#);
        let json = backend().call("flows_execute_graph", &args, Some("req-1")).await.unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["engine"], "rust");
        assert_eq!(value["runs"][0]["success"], false);
        assert_eq!(value["runs"][0]["error"], "No starting nodes found in the graph");
    }

    #[tokio::test]
    async fn uncovered_node_types_are_refused_with_their_names_before_anything_runs() {
        let args = format!(
            r#"{{{BASE},"runs":[{{"nodes":[{{"id":"a","type":"anothernode","data":{{}}}},{{"id":"b","type":"unknownnode","data":{{}}}}],"connections":[]}}]}}"#
        );
        let error = backend().call("flows_execute_graph", &args, None).await.unwrap_err();
        assert_eq!(error.code, "UNSUPPORTED_NODE_TYPES");
        assert!(error.message.ends_with("anothernode, unknownnode"), "{}", error.message);
    }

    #[test]
    fn the_refusal_text_is_shared_by_manual_and_launch() {
        let error = unsupported_node_types(&["a".to_string(), "b".to_string()]);
        assert_eq!(error.code, "UNSUPPORTED_NODE_TYPES");
        assert_eq!(error.message, "The Rust flow engine does not run these node types: a, b");
    }

    #[tokio::test]
    async fn bad_arguments_and_a_bad_instant_are_invalid_args() {
        let error = backend().call("flows_execute_graph", r#"{"context":"nope"}"#, None).await.unwrap_err();
        assert_eq!(error.code, "INVALID_ARGS");
        let args = format!(
            r#"{{{BASE},"deterministic":{{"nowIso":"yesterday","randomSeed":1,"timeZone":"UTC"}},"runs":[{{"nodes":[],"connections":[]}}]}}"#
        );
        let error = backend().call("flows_execute_graph", &args, None).await.unwrap_err();
        assert_eq!(error.code, "INVALID_ARGS");
    }

    #[tokio::test]
    async fn the_covered_list_is_the_engines() {
        let json = backend().call("flows_covered_node_types", "{}", None).await.unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        let expected: Vec<&str> = COVERED_NODE_TYPES.to_vec();
        assert_eq!(value["nodeTypes"], serde_json::json!(expected));
    }
}
