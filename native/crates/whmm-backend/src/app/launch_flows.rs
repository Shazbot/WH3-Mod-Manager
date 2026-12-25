//! The flow section of `startGame` (T6a3): the Rust flow executor with the version 17 cache (`flows_run_launch`), its
//! progress toasts, its notices, and what it leaves for the mod list (the flow packs and the packs they replaced).
//!
//! The enabled mods come from the request (audit Q10), not from the app state: `enabledMods` of the flow environment
//! is the request's enabled list in the renderer's order, the load order is that list sorted, and the launch list is
//! what the pack preparation left (`prepared.sorted_mods`). Everything a flow can reach beyond those (`allMods`, the
//! vanilla caches, the schema) is read from the app state like the manual flow run does.
use std::collections::HashSet;
use std::sync::Mutex;

use serde_json::json;
use whmm_core::json::Json;
use whmm_flows::launch::{LaunchOptions, LaunchTestFailures};

use super::prep::Prepared;
use super::{games, Captured, Launch, LaunchMod, StartGameResult, CANCELED_MESSAGE};
use super::LaunchOptions as StartOptions;
use crate::error::CANCELLED;
use crate::flows::{
    run_launch_flows, FlowAppDataArgs, FlowModRefArgs, FlowRunContext, FlowsExecuteGraphArgs,
    FlowsRunLaunchArgs,
};
use crate::vanilla_cache::{
    vanilla_caches_discard_corrupt, VanillaCacheKind, VanillaCachesDiscardCorruptArgs,
};

use super::super::feature::inputs::RealOps;
use super::super::folders::node_join;

/// What the flows left for the rest of the launch.
pub(super) struct FlowOutput {
    pub created_flow_packs: Vec<String>,
    pub replaced_pack_paths: Vec<String>,
    /// The terminal Native Patch contributions kept in backend memory (consumed by the native patch prepare).
    pub contributions_handle: Option<String>,
}

fn mod_ref(value: &Json) -> Option<FlowModRefArgs> {
    Some(FlowModRefArgs {
        name: value.get("name")?.as_str()?.to_owned(),
        path: value.get("path")?.as_str()?.to_owned(),
    })
}

/// [`mod_ref`] of a launch mod.
fn launch_ref(m: &LaunchMod) -> Option<FlowModRefArgs> {
    Some(FlowModRefArgs {
        name: m.name_str()?.to_owned(),
        path: m.path_str()?.to_owned(),
    })
}

fn as_serde(value: &Json) -> serde_json::Value {
    serde_json::from_str(&value.to_json_string()).unwrap_or(serde_json::Value::Null)
}

/// `userFlowOptions` and `packDataOverwrites`, passed to the flow run whole (absent: an empty object).
pub(super) fn flow_option_values(options: &StartOptions) -> (serde_json::Value, serde_json::Value) {
    let value = |option: &Option<Json>| option.as_ref().map_or(json!({}), as_serde);
    (value(&options.user_flow_options), value(&options.pack_data_overwrites))
}

/// Runs the launch flows. `Err` is the finished launch.
pub(super) async fn run_flows(
    launch: &mut Launch<'_>,
    captured: &Captured,
    enabled_in_ui: &[LaunchMod],
    prepared: &Prepared,
    options: &StartOptions,
) -> Result<FlowOutput, StartGameResult> {
    let state = launch.state.clone();
    let backend = launch.backend;
    let game = captured.game.clone();

    // No pack of the launch ships a flow: nothing to run, and nothing the caches or the schema are needed for.
    let paths: Vec<String> = prepared
        .sorted_mods
        .iter()
        .filter_map(|m| m.path_str().map(str::to_owned))
        .collect();
    let pack_game = whmm_core::pack::PackGame::from_id(&game);
    let any_flows = match pack_game {
        Some(pack_game) => backend
            .spawn_cpu(move || {
                paths
                    .iter()
                    .any(|path| whmm_flows::launch::pack_has_flows(path, pack_game))
            })
            .await
            .unwrap_or(true),
        None => true,
    };
    if !any_flows {
        log::info!("Flow execution skipped: no enabled pack ships a flow.");
        return Ok(FlowOutput {
            created_flow_packs: Vec::new(),
            replaced_pack_paths: Vec::new(),
            contributions_handle: None,
        });
    }

    // Everything the environment needs from the app state, in one read.
    let read = state.read(|inner| {
        let index = state.index_request_of(inner)?;
        let facts = inner
            .facts
            .as_ref()
            .ok_or_else(|| "The app state is not initialised".to_owned())?;
        let schema_name =
            games::schema_file_name(&game).ok_or_else(|| "Unsupported game".to_owned())?;
        let content_folder = inner
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|folders| folders.get(&game))
            .and_then(|folders| folders.get("contentFolder"))
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        let all_mods: Vec<FlowModRefArgs> = inner
            .fields
            .get("allMods")
            .and_then(Json::as_arr)
            .map(|mods| {
                mods.iter()
                    .filter(|m| !m.get("isDeleted").is_some_and(Json::is_truthy))
                    .filter_map(mod_ref)
                    .filter(|m| !m.path.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let modders_prefix = inner
            .fields
            .get("moddersPrefix")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        Ok::<_, String>((
            index,
            node_join(&[&facts.schema_dir, schema_name]),
            facts.app_version.clone(),
            content_folder,
            all_mods,
            modders_prefix,
        ))
    });
    let (index, schema_path, app_version, mods_folder, all_mods, modders_prefix) = match read {
        Ok(read) => read,
        Err(message) => {
            launch.report_error(&message);
            launch.clean_staging_after_failed_launch().await;
            return Err(StartGameResult::failed(message));
        }
    };
    let user_data = index.user_data_path.clone();

    // The vanilla caches are optional: without them the flows read the vanilla packs (`optional` of `runLaunchFlows`).
    let ops = RealOps {
        backend: backend.clone(),
        token: Some(launch.token.clone()),
    };
    let db_cache = match state
        .ensure_db_cache(&ops, &game, &captured.data_folder, &schema_path, &user_data)
        .await
    {
        Ok((path, _)) => path,
        Err(error) => {
            log::warn!(
                "Could not prepare vanilla caches for launch flows: {}",
                error.message
            );
            None
        }
    };
    let vanilla_index = backend.app().resolve_vanilla_index(&index, true).await.arg;
    if state.current_game() != game {
        let message = "The game changed while preparing launch flows.";
        launch.report_error(message);
        launch.clean_staging_after_failed_launch().await;
        return Err(StartGameResult::failed(message));
    }

    let launch_mods: Vec<FlowModRefArgs> =
        prepared.sorted_mods.iter().filter_map(launch_ref).collect();
    let mod_load_order: Vec<String> = LaunchMod::sorted(&state, enabled_in_ui.to_vec())
        .iter()
        .filter_map(launch_ref)
        .map(|m| m.path)
        .collect();
    let native_patch_packs: Vec<FlowModRefArgs> = {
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
            .chain(all_mods.iter().cloned())
            .filter(|pack| !pack.path.is_empty())
            .collect()
    };
    let load_orders: serde_json::Map<String, serde_json::Value> = prepared
        .sorted_mods
        .iter()
        .filter_map(|m| {
            let order = serde_json::Value::from(m.load_order?);
            Some((m.path_str()?.to_owned(), order))
        })
        .collect();
    let (user_flow_options, pack_data_overwrites) = flow_option_values(options);
    let launch_options: LaunchOptions = match serde_json::from_value(json!({
        "userFlowOptions": user_flow_options,
        "packPathSubstitutes": prepared.pack_path_substitutes,
        "cache": {
            "userDataPath": user_data,
            "appVersion": app_version,
            "schemaPath": schema_path,
            "legacyVanillaNames": games::vanilla_packs(&game),
            "loadOrders": load_orders,
            "packDataOverwrites": pack_data_overwrites,
        },
    })) {
        Ok(options) => options,
        Err(error) => {
            let message = format!("The flow launch options are not valid: {error}");
            launch.report_error(&message);
            launch.clean_staging_after_failed_launch().await;
            return Err(StartGameResult::failed(message));
        }
    };
    let args = FlowsRunLaunchArgs {
        environment: FlowsExecuteGraphArgs {
            context: FlowRunContext::Launch,
            game_path: captured.game_path.clone(),
            data_folder: captured.data_folder.clone(),
            mods_folder,
            app_data: FlowAppDataArgs {
                current_game: game.clone(),
                enabled_mods: enabled_in_ui.iter().filter_map(launch_ref).collect(),
                all_mods,
                all_vanilla_pack_names: index.pack_names.clone(),
                modders_prefix,
            },
            schema_path: Some(schema_path),
            user_data_path: Some(user_data),
            include_default_table_versions: true,
            include_deep_clone_references: true,
            mod_load_order: Some(mod_load_order),
            native_patch_packs,
            deterministic: None,
            runs: Vec::new(),
            vanilla_db_cache_path: db_cache.clone(),
            vanilla_pack_index: vanilla_index,
            onnx_runtime_path: state.facts().and_then(|facts| {
                super::super::launch_resources::staged_onnx_runtime(&facts.exe_dir, facts.is_packaged)
            }),
            utc_offset_minutes: launch.env.utc_offset_minutes,
            include_node_data: None,
            node_data_ids: None,
        },
        mods: launch_mods,
        launch: launch_options,
        test_failures: LaunchTestFailures::default(),
        // The native patch helper reads them from memory (`nativePatchLaunch`).
        native_patch_contributions_as_handle: game == "wh3",
    };

    // Each distinct progress message is one info toast (`announced` of `runLaunchFlows`).
    let announced = Mutex::new(HashSet::<String>::new());
    let reporter = launch.reporter.clone();
    let progress = std::sync::Arc::new(move |progress: crate::flows::FlowsLaunchProgress| {
        if let Some(message) = &progress.message {
            if !announced
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(message.clone())
            {
                return;
            }
            reporter.toast("info", message);
        }
        if let Some(name) = &progress.mod_name {
            log::info!(
                "Executing flows for pack: {name} ({}/{})",
                progress.completed + 1,
                progress.total
            );
        }
    });
    let context = backend.context_with_token(launch.token.clone());
    let response = match run_launch_flows(context, args, progress).await {
        Ok(response) => response,
        Err(error) => {
            if error.code == CANCELLED || launch.canceled() {
                return Err(StartGameResult::failed(CANCELED_MESSAGE));
            }
            launch.report_error(&error.message);
            launch.clean_staging_after_failed_launch().await;
            return Err(StartGameResult::failed(error.message));
        }
    };
    // From here the handle is the launch's to drop, whatever happens next.
    launch.contributions_handle = response.native_patch_contributions_handle.clone();
    let result = &response.launch;
    if let Some(error) = result.cache.as_ref().and_then(|cache| cache.error.as_ref()) {
        log::warn!("Failed to save flow execution cache: {error}");
    }
    if let (Some(reason), Some(path)) = (&result.vanilla_db_cache_corrupt_reason, &db_cache) {
        let discard = vanilla_caches_discard_corrupt(
            backend.context_with_token(launch.token.clone()),
            VanillaCachesDiscardCorruptArgs {
                kind: VanillaCacheKind::Db,
                game: game.clone(),
                path: path.clone(),
                reason: reason.clone(),
            },
        )
        .await;
        if let Err(error) = discard {
            log::warn!(
                "Could not discard the corrupt vanilla DB cache: {}",
                error.message
            );
        }
    }
    if let Some(error) = &result.launch_error {
        // "Native Patch flow failed: ..." and the flow output errors alike: a launch error with the staging cleanup.
        launch.report_error(error);
        launch.clean_staging_after_failed_launch().await;
        return Err(StartGameResult::failed(error.clone()));
    }
    let mut output = FlowOutput {
        created_flow_packs: Vec::new(),
        replaced_pack_paths: Vec::new(),
        contributions_handle: response.native_patch_contributions_handle.clone(),
    };
    if let Some(finalize) = &result.finalize {
        output
            .created_flow_packs
            .clone_from(&finalize.created_flow_packs);
        output
            .replaced_pack_paths
            .clone_from(&finalize.replaced_pack_paths);
        if !finalize.notices.is_empty() {
            log::warn!("Flow launch notices: {:?}", finalize.notices);
            // A warning only: the launch goes on, so this is not a launch error.
            launch.reporter.toasts("warning", &finalize.notices);
        }
    }
    if !output.replaced_pack_paths.is_empty() {
        log::info!(
            "Packs replaced by flow output: {:?}",
            output.replaced_pack_paths
        );
    }
    Ok(output)
}
