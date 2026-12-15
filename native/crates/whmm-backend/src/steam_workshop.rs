//! Local Steam Workshop operations (S6-2). Steam path resolution, HTTP lookup, and logging stay in TypeScript; Rust
//! owns subscription-file reads and the checked materialization of a resolved legacy pack.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkshopSubscriptionsArgs {
    /// Full Steam install path selected by the main process. UTF-16 keeps Windows path units intact.
    pub steam_install_path_units: Vec<u16>,
    /// Numeric Steam app id, e.g. `S2_APP_ID`.
    pub app_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopSubscriptionSeconds {
    pub workshop_id: String,
    /// Finite seconds; TypeScript multiplies by 1000 to preserve JS overflow behavior.
    pub subscribed_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopSubscriptionDiagnostic {
    pub path: String,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkshopSubscriptionsResult {
    pub user_ids: Vec<String>,
    pub subscriptions: Vec<WorkshopSubscriptionSeconds>,
    pub diagnostics: Vec<WorkshopSubscriptionDiagnostic>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LegacyWorkshopMaterializeArgs {
    /// Full Workshop content folder path; UTF-16 preserves Windows path units.
    pub content_folder_units: Vec<u16>,
    /// Basename of the existing `<id>_legacy.bin` file.
    pub source_basename: String,
    /// Safe `.pack` basename returned by the TypeScript HTTP lookup.
    pub destination_basename: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LegacyWorkshopMaterializeResult {
    /// `linked`, `copied`, `already_exists`, or `error`.
    pub outcome: String,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}

fn safe_basename(name: &str, windows_filename_rules: bool) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && (!windows_filename_rules || (!name.ends_with('.') && !name.ends_with(' ')))
        && (!windows_filename_rules
            || !name
                .chars()
                .any(|ch| (ch as u32) <= 0x1f || "<>:\"/\\|?*".contains(ch)))
        && Path::new(name).components().all(|part| matches!(part, Component::Normal(_)))
        && Path::new(name).file_name().is_some_and(|part| part == name)
}

fn is_symlink(metadata: &std::fs::Metadata) -> bool {
    crate::mod_files::metadata_is_link(metadata)
}

fn existing_destination(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if is_symlink(&metadata) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "destination is a symbolic link or reparse point",
        )),
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(io::Error::new(io::ErrorKind::InvalidInput, "destination is not an ordinary file")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MaterializeOutcome {
    Linked,
    Copied,
    AlreadyExists,
}

fn materialize_with(
    source: &Path,
    destination: &Path,
    mut link: impl FnMut(&Path, &Path) -> io::Result<()>,
    mut copy: impl FnMut(&Path, &Path) -> io::Result<bool>,
) -> io::Result<MaterializeOutcome> {
    existing_destination(destination)?;
    match link(source, destination) {
        Ok(()) => Ok(MaterializeOutcome::Linked),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if existing_destination(destination)? {
                Ok(MaterializeOutcome::AlreadyExists)
            } else {
                Err(error)
            }
        }
        Err(_) => match copy(source, destination) {
            Ok(true) => Ok(MaterializeOutcome::Copied),
            Ok(false) => {
                if existing_destination(destination)? {
                    Ok(MaterializeOutcome::AlreadyExists)
                } else {
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "destination appeared during copy"))
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if existing_destination(destination)? {
                    Ok(MaterializeOutcome::AlreadyExists)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        },
    }
}

pub(crate) fn materialize_legacy(args: LegacyWorkshopMaterializeArgs) -> Result<LegacyWorkshopMaterializeResult, CommandError> {
    if !safe_basename(&args.source_basename, false)
        || !args.source_basename.to_ascii_lowercase().ends_with("_legacy.bin")
        || args.destination_basename.len() <= 5
        || !safe_basename(&args.destination_basename, true)
        || !args.destination_basename.to_ascii_lowercase().ends_with(".pack")
    {
        return Err(CommandError::invalid_args("Legacy workshop source and destination must be safe basenames"));
    }
    let folder = path_from_units(&args.content_folder_units).ok_or_else(|| {
        CommandError::new("INVALID_PATH", "The Workshop content folder path is not valid on this platform")
    })?;
    if !folder.is_dir() {
        return Err(CommandError::new("INVALID_PATH", "The Workshop content folder is not a directory"));
    }
    let source = folder.join(&args.source_basename);
    let destination = folder.join(&args.destination_basename);
    if source.parent() != Some(folder.as_path()) || destination.parent() != Some(folder.as_path()) {
        return Err(CommandError::invalid_args("Legacy workshop paths must stay inside the content folder"));
    }
    match materialize_with(
        &source,
        &destination,
        |source, destination| fs::hard_link(source, destination),
        |source, destination| whmm_core::fs_safe::copy_if_absent(source, destination),
    ) {
        Ok(outcome) => Ok(LegacyWorkshopMaterializeResult {
            outcome: match outcome {
                MaterializeOutcome::Linked => "linked",
                MaterializeOutcome::Copied => "copied",
                MaterializeOutcome::AlreadyExists => "already_exists",
            }
            .to_owned(),
            error_code: None,
            error_message: None,
        }),
        Err(error) => Ok(materialize_error(error)),
    }
}

fn materialize_error(error: io::Error) -> LegacyWorkshopMaterializeResult {
    LegacyWorkshopMaterializeResult {
        outcome: "error".to_owned(),
        error_code: crate::config_io::error_code(&error),
        error_message: Some(error.to_string()),
    }
}

/// Hard-links or safely copies a legacy Workshop item to its resolved pack basename. HTTP lookup and scan policy
/// stay in TypeScript; this command validates paths and never follows an existing destination link.
#[specta::specta]
pub async fn legacy_workshop_materialize(
    ctx: CommandContext,
    args: LegacyWorkshopMaterializeArgs,
) -> Result<LegacyWorkshopMaterializeResult, CommandError> {
    ctx.backend().spawn_cpu(move || materialize_legacy(args)).await?
}

fn numeric_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit())
}

fn read_error(error: &std::io::Error, path: &Path) -> (Option<String>, String) {
    if path.is_dir() {
        (
            Some("EISDIR".to_owned()),
            "illegal operation on a directory, read".to_owned(),
        )
    } else {
        (error_code(error), error.to_string())
    }
}

fn users(steam_root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    if let Ok(bytes) = fs::read(steam_root.join("config").join("loginusers.vdf")) {
        if let Some(id) =
            whmm_core::game_paths::most_recent_login_user(&String::from_utf8_lossy(&bytes))
        {
            ids.push(id);
        }
    }
    if let Ok(entries) = fs::read_dir(steam_root.join("userdata")) {
        let mut directory_ids = Vec::new();
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if numeric_name(&name) {
                    directory_ids.push(name);
                }
            }
        }
        // Node's readdir result is lexically ordered for these directory names on supported Steam platforms.
        directory_ids.sort();
        ids.extend(directory_ids);
    }
    let mut seen = HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

pub(crate) fn read_subscriptions(steam_root: &Path, app_id: &str) -> SteamWorkshopSubscriptionsResult {
    let user_ids = users(steam_root);
    let mut subscriptions = Vec::new();
    let mut seen = HashSet::new();
    let mut diagnostics = Vec::new();
    for user_id in &user_ids {
        let path = steam_root
            .join("userdata")
            .join(user_id)
            .join("ugc")
            .join(format!("{app_id}_subscriptions.vdf"));
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error_code(&error).as_deref() == Some("ENOENT") => continue,
            Err(error) => {
                let (code, message) = read_error(&error, &path);
                diagnostics.push(WorkshopSubscriptionDiagnostic {
                    path: path.to_string_lossy().into_owned(),
                    code,
                    message,
                });
                continue;
            }
        };
        for (workshop_id, seconds) in
            whmm_core::game_paths::workshop_subscription_seconds(&String::from_utf8_lossy(&bytes))
        {
            if seen.insert(workshop_id.clone()) {
                subscriptions.push(WorkshopSubscriptionSeconds {
                    workshop_id,
                    subscribed_seconds: seconds,
                });
            }
        }
    }
    SteamWorkshopSubscriptionsResult {
        user_ids,
        subscriptions,
        diagnostics,
    }
}

/// Reads the local per-user Workshop subscription VDFs. Missing login/userdata/subscription files stay silent; other
/// subscription reads are returned for the caller's existing main-process log.
#[specta::specta]
pub async fn steam_workshop_read_subscriptions(
    ctx: CommandContext,
    args: SteamWorkshopSubscriptionsArgs,
) -> Result<SteamWorkshopSubscriptionsResult, CommandError> {
    if !numeric_name(&args.app_id) {
        return Err(CommandError::new(
            "INVALID_ARGS",
            "Steam app id must contain decimal digits only",
        ));
    }
    let path = path_from_units(&args.steam_install_path_units).ok_or_else(|| {
        CommandError::new(
            "INVALID_PATH",
            "The Steam install path is not valid on this platform",
        )
    })?;
    ctx.backend()
        .spawn_cpu(move || Ok(read_subscriptions(&path, &args.app_id)))
        .await?
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![steam_workshop_read_subscriptions, legacy_workshop_materialize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir() -> std::path::PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "whmm-workshop-subscriptions-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return path,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test fixture root: {error}"),
            }
        }
    }

    fn materialize(source: &Path, destination: &Path) -> io::Result<MaterializeOutcome> {
        materialize_with(
            source,
            destination,
            |source, destination| fs::hard_link(source, destination),
            whmm_core::fs_safe::copy_if_absent,
        )
    }

    #[test]
    fn legacy_materialize_hard_links_and_copy_falls_back_exclusively() {
        let root = temp_dir();
        let source = root.join("7_legacy.bin");
        fs::write(&source, b"legacy pack").unwrap();
        let linked = root.join("linked.pack");
        assert_eq!(materialize(&source, &linked).unwrap(), MaterializeOutcome::Linked);
        assert_eq!(fs::read(&linked).unwrap(), b"legacy pack");

        let copied = root.join("copied.pack");
        let outcome = materialize_with(
            &source,
            &copied,
            |_, _| Err(io::Error::new(io::ErrorKind::PermissionDenied, "link unavailable")),
            whmm_core::fs_safe::copy_if_absent,
        )
        .unwrap();
        assert_eq!(outcome, MaterializeOutcome::Copied);
        assert_eq!(fs::read(&copied).unwrap(), b"legacy pack");
        fs::remove_dir_all(root).unwrap();
    }


    #[test]
    fn legacy_materialize_treats_regular_files_as_success_after_eexist_in_both_paths() {
        let root = temp_dir();
        let source = root.join("7_legacy.bin");
        fs::write(&source, b"legacy pack").unwrap();

        let link_race = root.join("link-race.pack");
        assert_eq!(
            materialize_with(
                &source,
                &link_race,
                |_, destination| {
                    fs::write(destination, b"other creator")?;
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "already created"))
                },
                |_, _| panic!("copy must not run after link EEXIST"),
            )
            .unwrap(),
            MaterializeOutcome::AlreadyExists
        );

        let copy_race = root.join("copy-race.pack");
        assert_eq!(
            materialize_with(
                &source,
                &copy_race,
                |_, _| Err(io::Error::new(io::ErrorKind::PermissionDenied, "link unavailable")),
                |_, destination| {
                    fs::write(destination, b"other creator")?;
                    Ok(false)
                },
            )
            .unwrap(),
            MaterializeOutcome::AlreadyExists
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn legacy_materialize_refuses_destination_symlink_without_touching_target() {
        use std::os::unix::fs::symlink;
        let root = temp_dir();
        let source = root.join("7_legacy.bin");
        let target = root.join("target.pack");
        let destination = root.join("destination.pack");
        fs::write(&source, b"legacy pack").unwrap();
        fs::write(&target, b"keep me").unwrap();
        symlink(&target, &destination).unwrap();
        let error = materialize(&source, &destination).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&target).unwrap(), b"keep me");
        fs::remove_file(destination).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn legacy_materialize_rechecks_destination_link_when_link_reports_eexist() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let root = temp_dir();
            let source = root.join("7_legacy.bin");
            let target = root.join("target.pack");
            let destination = root.join("destination.pack");
            fs::write(&source, b"legacy pack").unwrap();
            fs::write(&target, b"keep me").unwrap();
            let result = materialize_with(
                &source,
                &destination,
                |_, destination| {
                    symlink(&target, destination)?;
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "created concurrently"))
                },
                |_, _| panic!("copy must not run after link EEXIST"),
            );
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(fs::read(&target).unwrap(), b"keep me");
            fs::remove_file(destination).unwrap();
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(windows)]
    #[test]
    fn legacy_materialize_refuses_destination_junction_without_touching_target() {
        use std::process::Command;
        use std::os::windows::process::CommandExt;

        fn create_junction(link: &Path, target: &Path) -> bool {
            let command = format!("/c mklink /J \"{}\" \"{}\"", link.display(), target.display());
            let status = Command::new("cmd")
                .raw_arg(command)
                .status()
                .expect("run mklink for junction fixture");
            status.success()
        }

        fn remove_junction(link: &Path) -> bool {
            let command = format!("/c rmdir \"{}\"", link.display());
            let status = Command::new("cmd")
                .raw_arg(command)
                .status()
                .expect("run rmdir for junction fixture cleanup");
            status.success()
        }

        let root = temp_dir();
        let source = root.join("7_legacy.bin");
        let target = root.join("target");
        let destination = root.join("destination.pack");
        fs::write(&source, b"legacy pack").unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep me").unwrap();
        let created = create_junction(&destination, &target);
        if !created {
            fs::remove_dir_all(&root).unwrap();
            assert!(created, "mklink /J failed");
        }
        let error_kind = materialize(&source, &destination).err().map(|error| error.kind());
        let target_bytes = fs::read(target.join("keep.txt")).ok();
        let removed = remove_junction(&destination);
        fs::remove_dir_all(root).unwrap();
        assert!(removed, "rmdir junction cleanup failed");
        assert_eq!(error_kind, Some(io::ErrorKind::PermissionDenied));
        assert_eq!(target_bytes.as_deref(), Some(&b"keep me"[..]));
    }

    #[cfg(windows)]
    #[test]
    fn legacy_materialize_rechecks_junction_when_link_reports_eexist() {
        use std::process::Command;
        use std::os::windows::process::CommandExt;

        let root = temp_dir();
        let source = root.join("7_legacy.bin");
        let target = root.join("target");
        let destination = root.join("destination.pack");
        fs::write(&source, b"legacy pack").unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep.txt"), b"keep me").unwrap();
        let result = materialize_with(
            &source,
            &destination,
            |_, destination| {
                let command = format!("/c mklink /J \"{}\" \"{}\"", destination.display(), target.display());
                let status = Command::new("cmd").raw_arg(command).status()?;
                if status.success() {
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "created concurrently"))
                } else {
                    Err(io::Error::other("mklink /J failed"))
                }
            },
            |_, _| panic!("copy must not run after link EEXIST"),
        );
        let error_kind = result.err().map(|error| error.kind());
        let target_bytes = fs::read(target.join("keep.txt")).ok();
        let command = format!("/c rmdir \"{}\"", destination.display());
        let status = Command::new("cmd").raw_arg(command).status().unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(status.success(), "rmdir junction cleanup failed with {status}");
        assert_eq!(error_kind, Some(io::ErrorKind::PermissionDenied));
        assert_eq!(target_bytes.as_deref(), Some(&b"keep me"[..]));
    }

    #[test]
    fn selects_most_recent_then_first_user_and_last_valid_duplicate_per_file() {
        let root = temp_dir();
        fs::create_dir_all(root.join("config")).unwrap();
        fs::write(
            root.join("config/loginusers.vdf"),
            "\"users\"\n{\n\"20\"\n{\n\"MostRecent\" 0\n}\n\"10\"\n{\n\"MostRecent\" \"1\"\n}\n}\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("userdata/10/ugc")).unwrap();
        fs::create_dir_all(root.join("userdata/20/ugc")).unwrap();
        fs::write(root.join("userdata/10/ugc/123_subscriptions.vdf"), "\"subscribedfiles\"\n{\n\"1\"\n{\n\"publishedfileid\" 5\n\"time_subscribed\" 8\n}\n\"2\"\n{\n\"publishedfileid\" 5\n\"time_subscribed\" 9\n}\n}\n").unwrap();
        fs::write(root.join("userdata/20/ugc/123_subscriptions.vdf"), "\"subscribedfiles\"\n{\n\"1\"\n{\n\"publishedfileid\" 5\n\"time_subscribed\" 10\n}\n}\n").unwrap();
        let got = read_subscriptions(&root, "123");
        assert_eq!(got.user_ids[0], "10");
        assert_eq!(
            got.subscriptions,
            vec![WorkshopSubscriptionSeconds {
                workshop_id: "5".into(),
                subscribed_seconds: 9.0
            }]
        );
        assert!(got.diagnostics.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subscription_files_use_utf8_replacement_and_non_missing_errors_are_reported() {
        let root = temp_dir();
        fs::create_dir_all(root.join("userdata/7/ugc")).unwrap();
        let path = root.join("userdata/7/ugc/123_subscriptions.vdf");
        fs::write(&path, b"\"subscribedfiles\"\n{\n\"1\"\n{\n\"publishedfileid\" \"1\"\n\"time_subscribed\" 2\n\"note\" \"bad\xfftext\"\n}\n}\n").unwrap();
        let got = read_subscriptions(&root, "123");
        assert_eq!(got.subscriptions.len(), 1);
        assert!(got.diagnostics.is_empty());
        fs::remove_file(&path).unwrap();
        fs::create_dir_all(&path).unwrap();
        assert_eq!(read_subscriptions(&root, "123").diagnostics.len(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
