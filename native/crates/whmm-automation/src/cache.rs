//! The part of `cacheService.ts` that exists so far: the cache folders are checked. The caches come later (H5).
use std::path::PathBuf;

use crate::error::{fs_error, AutomationError, Code, Result};
use crate::policy::FilesystemPolicy;

/// `validateConfiguredPaths`.
pub fn validate_configured_paths(
    policy: &FilesystemPolicy,
    cache_dir: Option<&str>,
    whmm_cache_dir: Option<&str>,
) -> Result<()> {
    let not_a_directory = |flag: &str, value: &str| {
        AutomationError::new(
            Code::IoAccess,
            format!("{flag} must be a directory: {value}"),
        )
    };
    if let Some(dir) = cache_dir.filter(|dir| !dir.is_empty()) {
        let dir = &crate::policy::resolve(dir);
        let canonical = policy.assert_read_target_path(dir)?;
        match std::fs::metadata(&canonical) {
            Ok(meta) if !meta.is_dir() => return Err(not_a_directory("--cache-dir", dir)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(fs_error(&e, "stat", &canonical)),
        }
    }
    if let Some(dir) = whmm_cache_dir.filter(|dir| !dir.is_empty()) {
        let dir = &crate::policy::resolve(dir);
        let canonical = policy.assert_read_path(dir)?;
        let meta = std::fs::metadata(&canonical).map_err(|e| fs_error(&e, "stat", &canonical))?;
        if !meta.is_dir() {
            return Err(not_a_directory("--whmm-cache-dir", dir));
        }
    }
    Ok(())
}

/// `defaultCliCacheDirectory`.
pub fn default_cache_directory(env: impl Fn(&str) -> Option<String>, home: &str) -> String {
    let join = |base: PathBuf, parts: &[&str]| {
        parts
            .iter()
            .fold(base, |path, part| path.join(part))
            .to_string_lossy()
            .into_owned()
    };
    if cfg!(windows) {
        let local = env("LOCALAPPDATA").filter(|v| !v.is_empty());
        return match local {
            Some(local) => join(local.into(), &["wh3mm"]),
            None => join(home.into(), &["AppData", "Local", "wh3mm"]),
        };
    }
    if cfg!(target_os = "macos") {
        return join(home.into(), &["Library", "Caches", "wh3mm"]);
    }
    match env("XDG_CACHE_HOME").filter(|v| v.starts_with('/')) {
        Some(root) => join(root.into(), &["wh3mm"]),
        None => join(home.into(), &[".cache", "wh3mm"]),
    }
}
