//! Read-only Steam Workshop subscription lookup (S6-2 step 1). Steam path resolution and logging stay in TypeScript;
//! this command owns loginusers/userdata enumeration and per-user subscription reads.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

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

fn read_subscriptions(steam_root: &Path, app_id: &str) -> SteamWorkshopSubscriptionsResult {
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
    collect_commands![steam_workshop_read_subscriptions]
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
