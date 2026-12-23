//! Launch flow orchestration. The caller supplies load order and owns the actual game launch.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use whmm_core::pack::{
    PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};

use crate::context::{FlowContext, ModRef};
use crate::data::FlowData;
use crate::executor::{execute_graph, GraphResult, GraphRun};
use crate::json::Json;
use crate::launch_cache::{CacheOptions, CacheReport, Session};
use crate::model::{is_native_patch_schema_connection, FailedReplacementSave};
use crate::paths::{basename, join};
use crate::prepare::{prepare_flow, FlowData as StoredGraph};
use crate::request::FlowsError;
use crate::EngineNodes;

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchOptions {
    #[serde(default)]
    pub user_flow_options: Json,
    #[serde(default)]
    pub pack_path_substitutes: HashMap<String, String>,
    pub cache: Option<CacheOptions>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchTestFailures {
    #[serde(default)]
    pub unremovable: Vec<String>,
    #[serde(default)]
    pub set_aside_fails: Vec<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub mods_with_flows: Vec<String>,
    pub per_mod: Vec<ModOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clear_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finalize: Option<FinalOutputs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mod_list: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache: Option<CacheReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vanilla_db_cache_corrupt_reason: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativePatchContribution {
    pub source_pack_path: String,
    pub source_mod_name: String,
    pub file_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModOutcome {
    #[serde(rename = "mod")]
    name: String,
    path_used: String,
    had_errors: bool,
    created_pack_paths: Vec<String>,
    replaced_pack_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native_patch_flow_error: Option<String>,
    notices: Vec<String>,
    outcomes: Vec<FlowOutcome>,
    #[serde(skip)]
    contributions: Vec<NativePatchContribution>,
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Ok,
    Refused,
    Failed,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FlowOutcome {
    flow_file_name: String,
    status: Status,
    saves: Vec<FailedReplacementSave>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinalOutputs {
    pub created_flow_packs: Vec<String>,
    pub replaced_pack_paths: Vec<String>,
    pub withheld_output_paths: Vec<String>,
    pub notices: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn flow_name(name: &str) -> bool {
    name.trim()
        .replace('/', "\\")
        .to_lowercase()
        .starts_with("whmmflows\\")
}

/// Whether the pack at `path` ships flows (a `whmmflows\\` entry). An unreadable pack has none.
pub fn pack_has_flows(path: &str, game: PackGame) -> bool {
    read_pack(path, game).is_ok_and(|reader| {
        reader
            .index()
            .entries
            .iter()
            .any(|entry| flow_name(&entry.name))
    })
}

fn read_pack(path: &str, game: PackGame) -> Result<PackReader, whmm_core::pack::PackError> {
    PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
}

fn path_key(path: &str) -> String {
    let path = path.replace('/', "\\");
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('\\') {
        match segment {
            "" | "." => {}
            ".." if segments
                .last()
                .is_some_and(|last| *last != ".." && !last.ends_with(':')) =>
            {
                segments.pop();
            }
            _ => segments.push(segment),
        }
    }
    let prefix = if path.starts_with("\\\\") {
        "\\\\"
    } else if path.starts_with('\\') {
        "\\"
    } else {
        ""
    };
    format!("{prefix}{}", segments.join("\\")).to_lowercase()
}

fn append_unique(items: &mut Vec<String>, item: &str) {
    if !items.iter().any(|existing| existing == item) {
        items.push(item.to_owned());
    }
}

fn save_records(result: &GraphResult<FlowData>) -> Vec<FailedReplacementSave> {
    result
        .results
        .iter()
        .filter_map(|(_, node)| {
            if !node.success {
                return node.failed_replacement_save.clone();
            }
            let Some(FlowData::Json(data)) = &node.data else {
                return None;
            };
            if data.get("type").and_then(Json::as_str) != Some("SaveResult") {
                return None;
            }
            Some(FailedReplacementSave {
                output_path: data
                    .get("savedTo")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_owned(),
                replaced_pack_paths: data
                    .get("replacedPackPaths")
                    .and_then(Json::as_arr)
                    .into_iter()
                    .flatten()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect(),
            })
        })
        .collect()
}

fn partial_refusals(result: &GraphResult<FlowData>) -> Option<Vec<&str>> {
    let failed: Vec<_> = result
        .results
        .iter()
        .map(|(_, node)| node)
        .filter(|node| !node.success)
        .collect();
    if result.error.is_some()
        || failed.is_empty()
        || failed.len() != result.failure_count
        || failed.iter().any(|node| !node.partial_save_refusal)
    {
        return None;
    }
    Some(
        failed
            .iter()
            .map(|node| {
                node.error
                    .as_deref()
                    .filter(|message| !message.is_empty())
                    .unwrap_or("partial table save refused")
            })
            .collect(),
    )
}

fn run_mod(
    ctx: &mut FlowContext,
    game: PackGame,
    item: &ModRef,
    options: &Json,
    cancelled: &dyn Fn() -> bool,
) -> Result<ModOutcome, FlowsError> {
    ctx.start_new_context();
    let path = ctx
        .pack_path_substitutes
        .get(&item.path)
        .unwrap_or(&item.path)
        .clone();
    ctx.flow_source_pack_path = Some(path.clone());
    ctx.flow_source_pack_name = Some(item.name.clone());
    let mut outcome = ModOutcome {
        name: item.name.clone(),
        path_used: path.clone(),
        ..ModOutcome::default()
    };
    let Ok(reader) = read_pack(&path, game) else {
        outcome.had_errors = true;
        return Ok(outcome);
    };
    let mut flows: Vec<_> = reader
        .index()
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| flow_name(&entry.name))
        .collect();
    flows.sort_by(|(_, a), (_, b)| whmm_core::js::cmp_utf16(&a.name, &b.name));
    for (index, entry) in flows {
        if cancelled() {
            return Err(FlowsError::Cancelled);
        }
        let flow_options = options
            .get(&item.name)
            .and_then(|pack| pack.get(&entry.name));
        let Ok(payload) = reader.read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) else {
            outcome.had_errors = true;
            continue;
        };
        let Ok(raw) = Json::parse(&String::from_utf8_lossy(&payload)) else {
            outcome.had_errors = true;
            continue;
        };
        if raw.get("isGraphEnabled").is_some_and(Json::is_truthy)
            && matches!(
                flow_options.and_then(|option| option.get("graphEnabled")),
                Some(Json::Bool(false))
            )
        {
            continue;
        }
        let Ok(graph) = serde_json::from_str::<StoredGraph>(&raw.to_json_string()) else {
            outcome.had_errors = true;
            continue;
        };
        let prepared = prepare_flow(
            &entry.name,
            &graph,
            &item.name,
            flow_options
                .and_then(|option| option.get("optionValues"))
                .and_then(Json::as_obj),
            &ctx.env.schemas,
        );
        ctx.flow_file_name = Some(entry.name.clone());
        let result = execute_graph(
            &GraphRun {
                nodes: &prepared.nodes,
                connections: &prepared.connections,
                node_configs: Some(&prepared.node_configs),
                reset_counters: false,
            },
            ctx,
            &mut EngineNodes,
            cancelled,
        )?;
        let status = if result.success {
            for node in &prepared.nodes {
                if node.node_type != "nativepatch"
                    || prepared.connections.iter().any(|edge| {
                        edge.source_id == node.id
                            && !is_native_patch_schema_connection(
                                Some(node),
                                edge.source_handle.as_deref(),
                            )
                    })
                {
                    continue;
                }
                let Some((_, output)) = result
                    .results
                    .iter()
                    .find(|(id, output)| id == &node.id && output.success)
                else {
                    continue;
                };
                if let Some(FlowData::Tables(tables)) = &output.data {
                    for table in &tables.tables {
                        if let (Some(file_name), Some(bytes)) = (
                            table
                                .output
                                .as_ref()
                                .and_then(|entry| entry.file_name.clone()),
                            table.table.raw.clone(),
                        ) {
                            outcome.contributions.push(NativePatchContribution {
                                source_pack_path: path.clone(),
                                source_mod_name: item.name.clone(),
                                file_name,
                                bytes: bytes.as_ref().clone(),
                            });
                        }
                    }
                }
            }
            Status::Ok
        } else {
            outcome.had_errors = true;
            let patch = prepared.nodes.iter().find(|node| {
                node.node_type == "nativepatch"
                    && !node.is_disabled()
                    && !result.skipped_node_ids.contains(&node.id)
            });
            if let Some(node) = patch {
                let reason = result
                    .results
                    .iter()
                    .find(|(id, _)| id == &node.id)
                    .and_then(|(_, node)| node.error.as_deref())
                    .or_else(|| {
                        result
                            .results
                            .iter()
                            .find(|(_, result)| !result.success)
                            .and_then(|(_, node)| node.error.as_deref())
                    })
                    .or(result.error.as_deref())
                    .unwrap_or("flow graph execution failed");
                outcome.native_patch_flow_error = Some(format!(
                    "{} :: {} :: node {}: {reason}",
                    item.name, entry.name, node.id
                ));
                break;
            }
            if let Some(refusals) = partial_refusals(&result) {
                for message in refusals {
                    outcome.notices.push(format!(
                        "{} :: {}: save refused: {message}",
                        item.name, entry.name
                    ));
                }
                Status::Refused
            } else {
                Status::Failed
            }
        };
        outcome.outcomes.push(FlowOutcome {
            flow_file_name: entry.name.clone(),
            status,
            saves: save_records(&result),
        });
    }
    let resolution = resolve(
        outcome
            .outcomes
            .iter()
            .map(|flow| (item.name.as_str(), flow)),
    );
    outcome.replaced_pack_paths = resolution.replaced;
    for flow in &outcome.outcomes {
        for save in &flow.saves {
            if resolution.loadable.contains(&path_key(&save.output_path)) {
                append_unique(&mut outcome.created_pack_paths, &save.output_path);
            }
        }
    }
    Ok(outcome)
}

struct Resolution {
    withheld: Vec<String>,
    replaced: Vec<String>,
    loadable: HashSet<String>,
    notices: Vec<String>,
}

#[derive(Clone, Copy)]
enum Withheld {
    Refused,
    Failed,
    Shared,
}

fn resolve<'a>(outcomes: impl Iterator<Item = (&'a str, &'a FlowOutcome)>) -> Resolution {
    let entries: Vec<_> = outcomes
        .flat_map(|(name, flow)| flow.saves.iter().map(move |save| (name, flow, save)))
        .collect();
    let mut reasons = vec![None; entries.len()];
    let mut order = Vec::new();
    for (index, (_, flow, save)) in entries.iter().enumerate() {
        if save.replaced_pack_paths.is_empty() {
            continue;
        }
        let reason = match flow.status {
            Status::Ok => continue,
            Status::Refused => Withheld::Refused,
            Status::Failed => Withheld::Failed,
        };
        reasons[index] = Some(reason);
        order.push(index);
    }
    while !order.is_empty() {
        let outputs: HashSet<_> = order
            .iter()
            .map(|&index| &entries[index].2.output_path)
            .filter(|path| !path.is_empty())
            .map(|path| path_key(path))
            .collect();
        let originals: HashSet<_> = order
            .iter()
            .flat_map(|&index| &entries[index].2.replaced_pack_paths)
            .map(|path| path_key(path))
            .collect();
        let before = order.len();
        for (index, (_, _, save)) in entries.iter().enumerate() {
            if reasons[index].is_none()
                && ((!save.output_path.is_empty()
                    && outputs.contains(&path_key(&save.output_path)))
                    || save
                        .replaced_pack_paths
                        .iter()
                        .any(|path| originals.contains(&path_key(path))))
            {
                reasons[index] = Some(Withheld::Shared);
                order.push(index);
            }
        }
        if before == order.len() {
            break;
        }
    }

    let mut result = Resolution {
        withheld: Vec::new(),
        replaced: Vec::new(),
        loadable: HashSet::new(),
        notices: Vec::new(),
    };
    for (index, (_, flow, save)) in entries.iter().enumerate() {
        if reasons[index].is_some() || flow.status == Status::Failed {
            continue;
        }
        for path in &save.replaced_pack_paths {
            append_unique(&mut result.replaced, path);
        }
        if !save.output_path.is_empty() {
            result.loadable.insert(path_key(&save.output_path));
        }
    }
    let mut output_positions = HashMap::new();
    for index in order {
        let (name, flow, save) = entries[index];
        let location = format!("{name} :: {}", flow.flow_file_name);
        let output = basename(&save.output_path);
        if !save.output_path.is_empty() {
            let at = output_positions
                .entry(path_key(&save.output_path))
                .or_insert(result.withheld.len());
            if *at == result.withheld.len() {
                result.withheld.push(save.output_path.clone());
            } else {
                result.withheld[*at].clone_from(&save.output_path);
            }
        }
        if !save.replaced_pack_paths.is_empty() {
            let why = match reasons[index].unwrap() {
                Withheld::Refused => "a save in this flow was refused for partial data",
                Withheld::Failed => "this flow failed",
                Withheld::Shared => "it shares its output file with, or replaces the same original as, another withheld replacement",
            };
            let originals = save
                .replaced_pack_paths
                .iter()
                .map(|path| basename(path))
                .collect::<Vec<_>>()
                .join(", ");
            let output = if output.is_empty() { "output" } else { output };
            result.notices.push(format!("{location}: the replacement {output} for {originals} was withheld because {why}. The original pack is loaded instead."));
        } else if flow.status != Status::Failed {
            result.notices.push(format!("{location}: the output {output} was withheld because it shares its file with a withheld replacement."));
        }
    }
    result
}

fn set_aside(path: &str, faults: &LaunchTestFailures) -> Result<(), String> {
    for number in 0.. {
        let suffix = if number == 0 {
            String::new()
        } else {
            number.to_string()
        };
        let target = format!("{path}.withheld{suffix}");
        match fs::symlink_metadata(&target) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if faults
            .set_aside_fails
            .iter()
            .any(|name| name == basename(path))
        {
            return Err(format!(
                "EPERM: operation not permitted, rename '{path}' -> '{target}'"
            ));
        }
        return match fs::rename(path, target) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        };
    }
    unreachable!()
}

fn finalize(outcomes: &[ModOutcome], faults: &LaunchTestFailures) -> FinalOutputs {
    let resolution = resolve(
        outcomes
            .iter()
            .flat_map(|item| item.outcomes.iter().map(|flow| (item.name.as_str(), flow))),
    );
    let created: Vec<_> = outcomes
        .iter()
        .flat_map(|item| &item.created_pack_paths)
        .filter(|path| resolution.loadable.contains(&path_key(path)))
        .cloned()
        .collect();
    let failures = resolution
        .withheld
        .iter()
        .filter_map(|path| {
            set_aside(path, faults)
                .err()
                .map(|reason| format!("{path} ({reason})"))
        })
        .collect::<Vec<_>>();
    let mut error = None;
    let mut notices: Vec<String> = outcomes
        .iter()
        .flat_map(|item| item.notices.iter().cloned())
        .collect();
    notices.extend(resolution.notices);
    if !failures.is_empty() {
        let stuck = failures.join("; ");
        if created.is_empty() {
            notices.push(format!("Could not move the withheld flow output aside (no flow pack loads, so the game does not see it): {stuck}"));
        } else {
            error = Some(format!("The launch was stopped: the withheld flow output could not be moved out of whmm_flows, and the game could load it instead of the original pack: {stuck}"));
        }
    }
    FinalOutputs {
        created_flow_packs: created,
        replaced_pack_paths: resolution.replaced,
        withheld_output_paths: resolution.withheld,
        notices,
        error,
    }
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    metadata.file_attributes() & 0x400 != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// A folder inside the flow output. Elsewhere than on Windows a mount inside it, or the home folder, stops the delete.
fn remove_subfolder(path: &Path) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        whmm_core::safe_delete::remove_tree(path, &[]).map_err(|error| error.into_io())
    }
    #[cfg(not(target_os = "linux"))]
    {
        fs::remove_dir_all(path)
    }
}

fn clear(path: &str, faults: &LaunchTestFailures) -> Result<(), String> {
    let dir = Path::new(path);
    // The listing below follows a link: the files of the folder it leads to are not ours to delete.
    #[cfg(not(windows))]
    if fs::symlink_metadata(dir).is_ok_and(|metadata| is_link(&metadata)) {
        return Err(format!("{path} is a symbolic link; WHMM does not empty the folder it points to"));
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return fs::create_dir(dir).map_err(|error| error.to_string());
        }
        Err(error) => return Err(error.to_string()),
    };
    for entry in &entries {
        if faults
            .unremovable
            .iter()
            .any(|name| entry.file_name() == name.as_str())
        {
            return Err(format!(
                "EBUSY: resource busy or locked, unlink '{}'",
                entry.path().display()
            ));
        }
    }
    for entry in entries {
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        let result = if is_link(&metadata) {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & 0x10 != 0 {
                    fs::remove_dir(&path)
                } else {
                    fs::remove_file(&path)
                }
            }
            #[cfg(not(windows))]
            fs::remove_file(&path)
        } else if metadata.is_dir() {
            remove_subfolder(&path)
        } else {
            fs::remove_file(&path)
        };
        result.map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Keep launch output writes and the read-modify-write of the shared cache in one sequence.
static LAUNCH_LOCK: Mutex<()> = Mutex::new(());

pub fn invalidate_launch_cache(user_data: &Path, game: &str) -> Result<bool, String> {
    let _launch_guard = LAUNCH_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    crate::launch_cache::invalidate(user_data, game)
}

fn mod_list(mods: &[ModRef], directory: &str, outputs: Option<&FinalOutputs>) -> String {
    let mut lines = mods
        .iter()
        .filter(|item| outputs.is_none_or(|out| !out.replaced_pack_paths.contains(&item.path)))
        .map(|item| format!("mod \"{}\";", item.name))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(out) = outputs.filter(|out| !out.created_flow_packs.is_empty()) {
        lines.push_str(&format!("\nadd_working_directory \"{directory}\";"));
        for path in &out.created_flow_packs {
            lines.push_str(&format!("\nmod \"{}\";", basename(path)));
        }
    }
    lines
}

pub fn run_launch(
    mut ctx: FlowContext,
    mods: &[ModRef],
    options: LaunchOptions,
    faults: &LaunchTestFailures,
    cancelled: &dyn Fn() -> bool,
    notify: impl Fn(Option<&str>, Option<&str>, usize, usize),
) -> Result<(LaunchResult, Vec<NativePatchContribution>), FlowsError> {
    let game = PackGame::from_id(&ctx.env.app_data.current_game)
        .ok_or_else(|| FlowsError::Invalid("Unknown game".into()))?;
    if ctx.is_manual_run
        || !Path::new(&ctx.env.game_path).is_absolute()
        || !Path::new(&ctx.env.game_path).is_dir()
    {
        return Err(FlowsError::Invalid(
            "Expected a launch context and an absolute game directory".into(),
        ));
    }
    let _launch_guard = LAUNCH_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if cancelled() {
        return Err(FlowsError::Cancelled);
    }
    let directory = join(&ctx.env.game_path, "whmm_flows");
    let cache = Session::open(&ctx.env, mods, &options);
    if let Some(hit) = cache.as_ref().and_then(|cache| cache.hit(&directory, mods)) {
        let no_flows = hit.mods_with_flows.is_empty();
        let outputs = (!no_flows).then_some(FinalOutputs {
            created_flow_packs: hit.pack_paths,
            replaced_pack_paths: hit.replaced_pack_paths,
            withheld_output_paths: Vec::new(),
            notices: Vec::new(),
            error: None,
        });
        if !no_flows {
            notify(Some("Using cached flow output..."), None, 0, 0);
        }
        let launch = LaunchResult {
            mods_with_flows: hit.mods_with_flows,
            cache: Some(hit.report),
            mod_list: Some(mod_list(mods, &directory, outputs.as_ref())),
            finalize: outputs,
            ..LaunchResult::default()
        };
        return Ok((launch, Vec::new()));
    }
    let mut items = Vec::new();
    for item in mods {
        if cancelled() {
            return Err(FlowsError::Cancelled);
        }
        if read_pack(&item.path, game).is_ok_and(|reader| {
            reader
                .index()
                .entries
                .iter()
                .any(|entry| flow_name(&entry.name))
        }) {
            items.push(item);
        }
    }
    let mut launch = LaunchResult {
        mods_with_flows: items.iter().map(|item| item.name.clone()).collect(),
        ..LaunchResult::default()
    };
    if !items.is_empty() {
        if let Err(error) = clear(&directory, faults) {
            launch.launch_error = Some(format!(
                "Could not clear flow output directory '{directory}': {error}"
            ));
            launch.clear_error = Some(error);
            return Ok((launch, Vec::new()));
        }
        ctx.pack_path_substitutes = options.pack_path_substitutes;
        notify(Some("Processing flows..."), None, 0, items.len());
        for (index, item) in items.iter().enumerate() {
            if cancelled() {
                return Err(FlowsError::Cancelled);
            }
            notify(None, Some(&item.name), index, items.len());
            let outcome = run_mod(&mut ctx, game, item, &options.user_flow_options, cancelled)?;
            launch.launch_error = outcome
                .native_patch_flow_error
                .as_ref()
                .map(|error| format!("Native Patch flow failed: {error}"));
            launch.per_mod.push(outcome);
            if launch.launch_error.is_some() {
                launch.vanilla_db_cache_corrupt_reason = ctx.vanilla_db_cache_corrupt;
                return Ok((launch, Vec::new()));
            }
        }
        notify(None, None, items.len(), items.len());
        let outputs = finalize(&launch.per_mod, faults);
        launch.launch_error.clone_from(&outputs.error);
        launch.finalize = Some(outputs);
    }
    if launch.launch_error.is_none() {
        let outputs = launch.finalize.as_ref();
        launch.mod_list = Some(mod_list(mods, &directory, outputs));
        if let Some(cache) = cache {
            launch.cache = Some(if launch.per_mod.iter().any(|outcome| outcome.had_errors) {
                CacheReport::action("skipped")
            } else {
                cache.store(
                    &directory,
                    ctx.determinism.clock.now_ms,
                    &items,
                    outputs.map_or(&[], |out| out.created_flow_packs.as_slice()),
                    outputs.map_or(&[], |out| out.replaced_pack_paths.as_slice()),
                    launch
                        .per_mod
                        .iter()
                        .any(|outcome| !outcome.contributions.is_empty()),
                )
            });
        }
    }
    let contributions = launch
        .per_mod
        .iter_mut()
        .flat_map(|item| std::mem::take(&mut item.contributions))
        .collect();
    launch.vanilla_db_cache_corrupt_reason = ctx.vanilla_db_cache_corrupt;
    Ok((launch, contributions))
}

#[cfg(all(test, target_os = "linux"))]
mod clear_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_linked_flow_folder_is_not_emptied_and_links_in_it_are_not_followed() {
        let root = std::env::temp_dir().join(format!("whmm-flows-clear-{}", std::process::id()));
        let (outside, flows) = (root.join("outside"), root.join("whmm_flows"));
        fs::create_dir_all(outside.join("sub")).unwrap();
        fs::write(outside.join("sub/keep"), "x").unwrap();
        let faults = LaunchTestFailures::default();
        symlink(&outside, &flows).unwrap();
        let error = clear(&flows.to_string_lossy(), &faults).unwrap_err();
        assert!(error.contains("is a symbolic link"), "{error}");
        assert!(outside.join("sub/keep").exists());
        fs::remove_file(&flows).unwrap();
        fs::create_dir_all(flows.join("old")).unwrap();
        symlink(&outside, flows.join("old/linked")).unwrap();
        symlink(&outside, flows.join("linked")).unwrap();
        clear(&flows.to_string_lossy(), &faults).unwrap();
        assert_eq!(fs::read_dir(&flows).unwrap().count(), 0);
        assert!(outside.join("sub/keep").exists());
        fs::remove_dir_all(root).unwrap();
    }
}
