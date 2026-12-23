//! The environment of the programs the app starts. The Linux package (`whmm-launcher`) sets variables that point GTK
//! and WebKitGTK at the bundled files; none of them may reach Steam, the game, `xdg-open` or any other program. For each
//! variable it changes, the launcher records the user's own value in `WHMM_HOST_ENV_<NAME>`: `=<value>`, or `-` when
//! it was not set. Without those records (Windows, a development run) `restore` changes nothing.
use std::ffi::{OsStr, OsString};
use std::process::Command;

pub const MARKER_PREFIX: &str = "WHMM_HOST_ENV_";
/// Variables between the launcher and the app; no other program gets them.
pub const INTERNAL: [&str; 3] = ["WHMM_BUNDLE", "WHMM_LAUNCHER", "WHMM_READY_FILE"];

/// Starts `command` detached on Unix, as Node's `detached: true` does: a session of its own, so it has no controlling
/// terminal and nothing sent to the app's session or process group reaches it. (macOS: its own process group.)
#[cfg(unix)]
pub fn detach(command: &mut Command) {
    use std::os::unix::process::CommandExt;
    #[cfg(target_os = "linux")]
    // SAFETY: `setsid` is async-signal-safe, and nothing else runs between fork and exec.
    #[allow(unsafe_code)]
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    #[cfg(not(target_os = "linux"))]
    command.process_group(0);
}

/// Gives `command` the user's environment back. Call it before setting variables of its own.
pub fn restore(command: &mut Command) {
    restore_from(command, std::env::vars_os());
}

fn restore_from(command: &mut Command, vars: impl Iterator<Item = (OsString, OsString)>) {
    for (key, record) in vars {
        let Some(name) = key.to_str() else { continue };
        if INTERNAL.contains(&name) {
            command.env_remove(&key);
        } else if let Some(original) = name.strip_prefix(MARKER_PREFIX) {
            match original_value(&record) {
                Some(value) => command.env(original, value),
                None => command.env_remove(original),
            };
            command.env_remove(&key);
        }
    }
}

/// The value a record holds; `None` when the variable was not set.
pub fn original_value(record: &OsStr) -> Option<OsString> {
    let bytes = record.as_encoded_bytes();
    let rest = bytes.strip_prefix(b"=")?;
    // SAFETY: the split is right after an ASCII byte, which keeps the encoding valid.
    #[allow(unsafe_code)]
    Some(unsafe { OsString::from_encoded_bytes_unchecked(rest.to_vec()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_puts_back_the_users_values_and_drops_the_records() {
        let vars = [
            ("LD_LIBRARY_PATH", "/bundle/lib"),
            ("WHMM_HOST_ENV_LD_LIBRARY_PATH", "=/users/own"),
            ("GTK_PATH", "/bundle/gtk"),
            ("WHMM_HOST_ENV_GTK_PATH", "-"),
            ("WHMM_BUNDLE", "/bundle/lib"),
            ("HOME", "/home/u"),
        ];
        let mut command = Command::new("child");
        restore_from(&mut command, vars.iter().map(|(k, v)| (k.into(), v.into())));
        let mut changes: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        changes.sort();
        let change = |k: &str, v: Option<&str>| (k.to_owned(), v.map(str::to_owned));
        assert_eq!(
            changes,
            vec![
                change("GTK_PATH", None),
                change("LD_LIBRARY_PATH", Some("/users/own")),
                change("WHMM_BUNDLE", None),
                change("WHMM_HOST_ENV_GTK_PATH", None),
                change("WHMM_HOST_ENV_LD_LIBRARY_PATH", None),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn nothing_changes_without_records() {
        let mut command = Command::new("child");
        restore_from(
            &mut command,
            [("HOME".into(), "/home/u".into())].into_iter(),
        );
        assert_eq!(command.get_envs().count(), 0);
    }
}
