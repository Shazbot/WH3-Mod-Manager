//! `resolveNativePatchLaunchInvocation` of `launch.ts`.
use std::path::Path;

use super::files::{ensure_helper_in_app_data, to_wine_path};
use super::host::LaunchHost;
use super::protontricks::{find_protontricks, flatpak_run_args, Protontricks};
use super::{Invocation, LaunchFiles, Launcher, Platform};

pub struct InvocationInput<'a> {
    pub app_data_path: &'a Path,
    /// The helper exe to copy into the app-data folder.
    pub helper_resource_path: &'a Path,
    pub plan_files: &'a LaunchFiles,
    pub platform: &'a Platform,
    pub steam_id: &'a str,
}

/// How the helper is started: directly on Windows, through `protontricks-launch` (native or Flatpak) on Linux. Errors
/// carry the TS texts.
pub fn resolve_launch_invocation(host: &dyn LaunchHost, input: &InvocationInput) -> Result<Invocation, String> {
    if !matches!(input.platform, Platform::Win32 | Platform::Linux) {
        return Err(format!("Native patch startup is supported on Windows and Linux only (received {}).", input.platform.name()));
    }
    let helper_path = ensure_helper_in_app_data(input.app_data_path, input.helper_resource_path)?.to_string_lossy().into_owned();
    let files = input.plan_files;
    let text = |path: &Path| path.to_string_lossy().into_owned();
    if *input.platform != Platform::Linux {
        return Ok(Invocation {
            command: helper_path.clone(),
            args: vec![
                "--plan".into(),
                text(&files.plan_path),
                "--status".into(),
                text(&files.status_path),
                "--release".into(),
                text(&files.release_path),
                "--cancel".into(),
                text(&files.cancel_path),
                "--decision".into(),
                text(&files.decision_path),
            ],
            helper_path,
            launcher: Launcher::Windows,
        });
    }
    let protontricks = find_protontricks("protontricks-launch", |command| host.find_executable(command), |flatpak| host.probe_flatpak(flatpak))
        .ok_or("Native patch startup requires native or Flatpak Protontricks for Steam app 1142710.")?;
    let helper_args: Vec<String> = [
        ("--plan", &files.plan_path),
        ("--status", &files.status_path),
        ("--release", &files.release_path),
        ("--cancel", &files.cancel_path),
        ("--decision", &files.decision_path),
    ]
    .into_iter()
    .flat_map(|(flag, path)| [flag.to_string(), to_wine_path(&text(path))])
    .collect();
    let target = ["--cwd-app".to_string(), "--appid".to_string(), input.steam_id.to_string(), helper_path.clone()];
    let (command, mut args, launcher) = match protontricks {
        Protontricks::Native(path) => (path, Vec::new(), Launcher::Protontricks),
        Protontricks::Flatpak(flatpak) => {
            let helper_directory = Path::new(&helper_path).parent().map(|parent| parent.to_string_lossy().into_owned()).unwrap_or_else(|| ".".to_string());
            let grants = [format!("{helper_directory}:rw"), format!("{}:rw", files.run_directory.to_string_lossy())];
            (flatpak, flatpak_run_args(&grants, "protontricks-launch"), Launcher::FlatpakProtontricks)
        }
    };
    args.extend(target);
    args.extend(helper_args);
    Ok(Invocation { command, args, helper_path, launcher })
}
