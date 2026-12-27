//! The WH3 native patch section of `startGame` (T6a3): prepare the plan from the final packs, hand the launch to the
//! helper (which holds the game suspended until the patches apply), and map what comes back.
//!
//! The helper outlives the call only when it could not confirm that it stopped the game it was holding
//! (`nativeHelperMayBeRunning`): then the launch files and the staged mods stay. A quit cancels the helper through the
//! launch's token (audit Q5), which stops the wait and has the helper release the held game's hold by cancelling it.
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use whmm_native_patches::helper::host::random_uuid;
use whmm_native_patches::helper::SystemHost;

use super::prep::OverwritePack;
use super::{
    LaunchMod,
    game_arguments, normalize_path, Captured, Launch, StartGameResult, CANCELED_MESSAGE,
    PROCESS_PLATFORM,
};
use crate::native_patches::{
    launch_prepared, prepare_plan, skipped_event, AttemptSink, CancelHost, NativePatchesLaunchArgs,
    NativePatchesPrepareArgs, PreparePackArgs, SkippedSink,
};

const HELPER_FILE: &str = "WH3NativePatchHelper.exe";
const WH3_STEAM_ID: &str = "1142710";

pub(super) struct NativeInput<'a> {
    pub captured: &'a Captured,
    pub executable: &'a Path,
    pub mod_list_file: &'a str,
    pub save_name: Option<&'a str>,
    /// The mods that load as themselves, after the flow replacements (`enabledModsToLoad`).
    pub mods: &'a [LaunchMod],
    /// The overwrite packs no flow replaced.
    pub overwrite_entries: &'a [OverwritePack],
    pub substitutes: &'a HashMap<String, String>,
    pub temp_pack: Option<&'a Path>,
    pub created_flow_packs: &'a [String],
    /// Every mod of the request (`mods` of `startGame`), for the display names.
    pub request_mods: &'a [LaunchMod],
    /// What Workshop staging left (the staged mods' folder and names).
    pub staging: &'a super::staging::StagedView,
    /// An Epic game: the helper is not used, a mod with native patches is only reported.
    pub epic: bool,
}

pub(super) enum NativeResult {
    /// The helper released the game.
    Started,
    /// No patch applies (none, or every optional one was skipped): start the game normally.
    Unpatched,
    /// The launch ends here (a prepare error, or a quit); already reported.
    Failed(StartGameResult),
    /// The helper could not start the game; the caller reports `message` (log) and `user_message` (toast, outcome).
    LaunchFailed {
        message: String,
        user_message: String,
    },
}

/// `getModSortName` without the HTML entity decoding of `decodeModText`.
pub(super) fn sort_name(m: &LaunchMod) -> String {
    let human = m.human_name.trim();
    if human.is_empty() {
        m.name.clone()
    } else {
        human.to_owned()
    }
}

fn is_pack_file(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| extension.eq_ignore_ascii_case("pack"))
        && !path.ends_with('/')
}

fn join(directory: &str, name: &str) -> String {
    Path::new(directory)
        .join(name)
        .to_string_lossy()
        .into_owned()
}

/// The file the game loads a mod of the list from: a staged Workshop mod from the staging folder, a data pack (also
/// one a Workshop mod of the same name hides behind, and a modding-folder pack) from the data folder.
pub(super) fn loaded_pack_path(m: &LaunchMod, staging: &super::staging::StagedView, data_folder: &str) -> String {
    let lower = m.name.to_lowercase();
    if let (true, Some(destination)) =
        (staging.staged_mod_names.contains(&lower), staging.destination_path.as_deref())
    {
        return join(destination, &m.name);
    }
    let in_staged_directory = staging
        .staged_directories
        .contains(&crate::file_identity::node_resolve(&m.mod_directory).to_lowercase());
    let shadows_data_pack =
        (m.is_workshop || in_staged_directory) && staging.real_data_pack_names.contains(&lower);
    if shadows_data_pack || m.is_in_modding {
        join(data_folder, &m.name)
    } else {
        m.path.clone()
    }
}

/// Where the helper looks for itself: the packaged copy, else the repository's (`nativePatchHelperResourceCandidates`).
fn helper_candidates(launch: &Launch<'_>) -> (String, Option<String>) {
    if let Some(path) = &launch.env.native_patch_helper {
        return (path.to_string_lossy().into_owned(), None);
    }
    let exe_dir = launch
        .state
        .facts()
        .map(|facts| facts.exe_dir)
        .unwrap_or_default();
    let packaged = [
        Path::new(&exe_dir).join("resources").join(HELPER_FILE),
        Path::new(&exe_dir).join(HELPER_FILE),
    ];
    let resource = packaged
        .iter()
        .find(|path| path.exists())
        .unwrap_or(&packaged[0])
        .to_string_lossy()
        .into_owned();
    let is_packaged = launch.state.facts().is_some_and(|facts| facts.is_packaged);
    let development = super::super::launch_resources::development_root(is_packaged)
        .map(|root| root.join("tools").join("nativePatchHelper").join(HELPER_FILE));
    (resource, development.map(|path| path.to_string_lossy().into_owned()))
}

pub(super) async fn launch_wh3(launch: &mut Launch<'_>, input: &NativeInput<'_>) -> NativeResult {
    let captured = input.captured;
    let backend = launch.backend;

    // The packs as the game loads them, in launch order.
    let mod_pack_paths: Vec<String> = input
        .mods
        .iter()
        .map(|m| loaded_pack_path(m, input.staging, &captured.data_folder))
        .collect();
    let enabled_pack_paths: Vec<String> = mod_pack_paths
        .iter()
        .cloned()
        .chain(
            input
                .temp_pack
                .map(|path| path.to_string_lossy().into_owned()),
        )
        .chain(
            input
                .overwrite_entries
                .iter()
                .map(|entry| entry.target_path.clone()),
        )
        .chain(input.created_flow_packs.iter().cloned())
        .filter(|path| is_pack_file(path))
        .collect();
    let names_by_path: HashMap<String, String> = mod_pack_paths
        .iter()
        .zip(input.mods)
        .map(|(path, m)| (normalize_path(path), sort_name(m)))
        .collect();
    let names_by_file: HashMap<String, String> = input
        .request_mods
        .iter()
        .map(|m| (m.name.to_lowercase(), sort_name(m)))
        .collect();
    let mut source_paths: HashMap<String, Vec<String>> = HashMap::new();
    for (path, m) in mod_pack_paths.iter().zip(input.mods) {
        source_paths
            .entry(normalize_path(path))
            .or_default()
            .push(m.path.clone());
    }
    for entry in input.overwrite_entries {
        let sources = source_paths
            .entry(normalize_path(&entry.target_path))
            .or_default();
        sources.push(entry.source_path.clone());
        if let Some(substitute) = input.substitutes.get(&entry.source_path) {
            sources.push(substitute.clone());
        }
    }
    // Of two packs with the same file the game takes the one listed first in the mod list, so the planner, where the
    // higher number wins, counts down.
    let packs: Vec<PreparePackArgs> = enabled_pack_paths
        .iter()
        .enumerate()
        .map(|(position, path)| {
            let file_name = path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(path)
                .to_lowercase();
            PreparePackArgs {
                path: path.clone(),
                priority: (enabled_pack_paths.len() - 1 - position) as f64,
                display_name: names_by_path
                    .get(&normalize_path(path))
                    .or_else(|| names_by_file.get(&file_name))
                    .cloned(),
                source_paths: source_paths.get(&normalize_path(path)).cloned(),
            }
        })
        .collect();
    let vanilla_names = launch
        .state
        .read(|inner| inner.all_vanilla_pack_names.clone());
    let data_folder = captured.data_folder.clone();
    let vanilla_paths: Vec<String> = match backend
        .spawn_cpu(move || {
            vanilla_names
                .iter()
                .map(|name| join(&data_folder, name))
                .filter(|path| Path::new(path).exists() && is_pack_file(path))
                .collect::<Vec<_>>()
        })
        .await
    {
        Ok(paths) => paths,
        Err(error) => {
            launch.report_error(&error.message);
            launch.clean_staging_after_failed_launch().await;
            return NativeResult::Failed(StartGameResult::failed(error.message));
        }
    };
    let vanilla_count = vanilla_paths.len() as f64;
    let effective: Vec<PreparePackArgs> = vanilla_paths
        .iter()
        .enumerate()
        .map(|(priority, path)| PreparePackArgs {
            path: path.clone(),
            priority: priority as f64 - vanilla_count,
            display_name: None,
            source_paths: None,
        })
        .chain(packs.iter().map(|pack| PreparePackArgs {
            priority: vanilla_count + pack.priority,
            ..pack.clone()
        }))
        .collect();

    // The skipped-package notices of the prepare and of the retries: a warn policy is a warning toast, the rest a log.
    let reporter = launch.reporter.clone();
    let is_epic = input.epic;
    let on_skipped: SkippedSink = Arc::new(move |notice| {
        if is_epic {
            return;
        }
        let event = skipped_event(None, notice);
        match &event.user_message {
            Some(user_message) => reporter.report_error_with(&event.log_message, user_message),
            None => log::info!("{}", event.log_message),
        }
    });
    let prepared = prepare_plan(
        backend,
        NativePatchesPrepareArgs {
            run_id: random_uuid(),
            target_path: input.executable.to_string_lossy().into_owned(),
            packs,
            effective,
            // Consumed by the prepare, also when it fails.
            contributions_handle: launch.contributions_handle.take(),
        },
        on_skipped.clone(),
    )
    .await;
    if input.epic {
        // The helper starts the game itself, which would lose Epic's sign-in: patches are not applied, only announced.
        let has_patches = match &prepared {
            Ok(prepared) => {
                if let Some(handle) = &prepared.plan_handle {
                    crate::native_patch_handles::discard(handle);
                }
                prepared.plan_handle.is_some() || prepared.error.is_some()
            }
            Err(error) => {
                log::warn!("Native patches could not be checked: {}", error.message);
                false
            }
        };
        if has_patches {
            let message = launch.translate("epicNativePatchesUnsupported", None, &[]);
            log::warn!("{message}");
            launch.log(&message);
            launch.toast("warning", &message);
        }
        return NativeResult::Unpatched;
    }
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            launch.report_error(&error.message);
            launch.clean_staging_after_failed_launch().await;
            return NativeResult::Failed(StartGameResult::failed(error.message));
        }
    };
    if let Some(error) = &prepared.error {
        // A pack that could not be indexed, or a package that cannot be planned: the game does not start.
        let user_message = prepared
            .user_message
            .clone()
            .unwrap_or_else(|| error.message.clone());
        launch
            .reporter
            .report_error_with(&error.message, &user_message);
        launch.clean_staging_after_failed_launch().await;
        return NativeResult::Failed(StartGameResult::failed(user_message));
    }
    launch.plan_handle = prepared.plan_handle.clone();
    let Some(plan_handle) = prepared.plan_handle.clone() else {
        // No patch at all.
        return NativeResult::Unpatched;
    };
    for package in &prepared.packages {
        let message = format!(
            "Native patch {}@{}: {} ({})",
            package.id, package.version, package.source_pack_path, package.manifest_path
        );
        // `log(message)` and the `handleLog` of the main window: both reach the log panel.
        launch.log(&message);
        launch.log(&message);
    }
    if launch.canceled() {
        launch.clean_staging_after_failed_launch().await;
        return NativeResult::Failed(StartGameResult::failed(CANCELED_MESSAGE));
    }

    let (helper_resource_path, helper_development_path) = helper_candidates(launch);
    let args = NativePatchesLaunchArgs {
        plan_handle,
        app_data_path: launch
            .state
            .facts()
            .map(|facts| facts.user_data_dir)
            .unwrap_or_default(),
        platform: launch
            .env
            .native_patch_platform
            .clone()
            .unwrap_or_else(|| PROCESS_PLATFORM.to_owned()),
        steam_id: WH3_STEAM_ID.to_owned(),
        game_arguments: game_arguments(input.mod_list_file, input.save_name),
        game_working_directory: captured.game_path.clone(),
        helper_resource_path,
        helper_development_path,
    };
    let attempt_reporter = launch.reporter.clone();
    let on_attempt: AttemptSink = Arc::new(move |invocation| {
        let description = std::iter::once(&invocation.command)
            .chain(invocation.args.iter())
            .map(|part| serde_json::to_string(part).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" ");
        log::info!("Native patch helper launch: {description}");
        attempt_reporter.log("Preparing native patch startup activation.");
    });
    let token = launch.token.clone();
    let host = Arc::new(CancelHost {
        inner: SystemHost::new(),
        cancelled: Arc::new(move || token.is_cancelled()),
    });
    launch.helper_may_run = true;
    let outcome = launch_prepared(host, args, on_skipped, on_attempt).await;
    // The handle was consumed by the launch, whatever it ended with.
    launch.plan_handle = None;
    let result = match outcome {
        Ok(result) => result,
        Err(error) => {
            // The launch thread died: nothing says what the helper did, so its files stay.
            let message = format!(
                "{} Startup state is unknown; launch files and staged mods were retained. Check the game process before trying again.",
                error.message
            );
            return NativeResult::LaunchFailed {
                user_message: message.clone(),
                message,
            };
        }
    };
    match result.kind.as_str() {
        "started" => NativeResult::Started,
        "unpatched" => {
            launch.helper_may_run = false;
            NativeResult::Unpatched
        }
        _ => {
            let acknowledged = result.cancellation_acknowledged == Some(true);
            launch.helper_may_run = !acknowledged;
            if launch.canceled() && acknowledged {
                // The application is quitting and the helper has stopped: nothing to tell the user.
                launch.clean_staging_after_failed_launch().await;
                return NativeResult::Failed(StartGameResult::failed(CANCELED_MESSAGE));
            }
            let message = result
                .message
                .clone()
                .unwrap_or_else(|| "Native patch helper launch failed.".to_owned());
            let message = if acknowledged {
                message
            } else {
                format!("{message} Startup state is unknown; launch files and staged mods were retained. Check the game process before trying again.")
            };
            NativeResult::LaunchFailed {
                user_message: result
                    .user_message
                    .clone()
                    .unwrap_or_else(|| message.clone()),
                message,
            }
        }
    }
}
