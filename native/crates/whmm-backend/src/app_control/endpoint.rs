//! Where the control pipe or socket lives: `src/appControl/endpoint.ts` (which the CLI and MCP keep using to find it)
//! computed in Rust. `test/fixtures/appControl/endpoint.json` freezes the TypeScript results; the Rust test below and a
//! Vitest test replay it, so the two cannot drift.

/// Name of the per-user pipe or socket: `wh3mm-control-<user name, lower-cased as JavaScript does>`.
pub fn pipe_name(user_name: &str) -> String {
    format!("wh3mm-control-{}", user_name.to_lowercase())
}

/// `path.posix.join(dir, name)` for the shapes a runtime directory has (absolute, no symlinks to follow).
fn posix_join(dir: &str, name: &str) -> String {
    let joined = format!("{dir}/{name}");
    let rooted = joined.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => match parts.last() {
                Some(last) if *last != ".." => {
                    parts.pop();
                }
                _ if rooted => {}
                _ => parts.push(".."),
            },
            other => parts.push(other),
        }
    }
    let body = parts.join("/");
    if rooted {
        format!("/{body}")
    } else {
        body
    }
}

/// `os.tmpdir()` on POSIX: `TMPDIR`, `TMP`, `TEMP`, else `/tmp`, without a trailing slash.
fn node_tmpdir(env: &dyn Fn(&str) -> Option<String>) -> String {
    let dir = ["TMPDIR", "TMP", "TEMP"].iter().find_map(|name| env(name).filter(|value| !value.is_empty()));
    let dir = dir.unwrap_or_else(|| "/tmp".to_owned());
    if dir.len() > 1 && dir.ends_with('/') {
        dir[..dir.len() - 1].to_owned()
    } else {
        dir
    }
}

/// The endpoint for `user_name` on Windows (`windows: true`) or elsewhere.
pub fn endpoint_for(windows: bool, user_name: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let name = pipe_name(user_name);
    if windows {
        return format!(r"\\.\pipe\{name}");
    }
    let runtime_dir = env("XDG_RUNTIME_DIR").filter(|value| !value.is_empty()).unwrap_or_else(|| node_tmpdir(env));
    posix_join(&runtime_dir, &format!("{name}.sock"))
}

/// The signed-in user's name as `os.userInfo().username` reports it.
#[cfg(windows)]
pub fn current_user_name() -> String {
    use windows_sys::Win32::System::WindowsProgramming::GetUserNameW;
    let mut buffer = [0u16; 257];
    let mut length = buffer.len() as u32;
    // SAFETY: `buffer` holds `length` UTF-16 units; the call writes at most that many, including the terminator.
    let ok = unsafe { GetUserNameW(buffer.as_mut_ptr(), &mut length) };
    if ok != 0 && length > 0 {
        return String::from_utf16_lossy(&buffer[..(length as usize - 1)]);
    }
    std::env::var("USERNAME").unwrap_or_default()
}

#[cfg(unix)]
pub fn current_user_name() -> String {
    // SAFETY: `getpwuid_r` fills `pwd` and `buffer`, which outlive the read of `pw_name` below.
    unsafe {
        let mut pwd: libc::passwd = std::mem::zeroed();
        let mut buffer = vec![0u8; 4096];
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let status = libc::getpwuid_r(libc::geteuid(), &mut pwd, buffer.as_mut_ptr().cast(), buffer.len(), &mut result);
        if status == 0 && !result.is_null() {
            return std::ffi::CStr::from_ptr(pwd.pw_name).to_string_lossy().into_owned();
        }
    }
    std::env::var("USER").unwrap_or_default()
}

/// The endpoint of this process's user on this platform (`appControlEndpoint()`).
pub fn current_endpoint() -> String {
    endpoint_for(cfg!(windows), &current_user_name(), &|name| std::env::var(name).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("../../../../../test/fixtures/appControl/endpoint.json");

    #[test]
    fn matches_the_typescript_results() {
        let fixture: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        for case in fixture["pipeNames"].as_array().unwrap() {
            let user = case["user"].as_str().unwrap();
            assert_eq!(pipe_name(user), case["pipeName"].as_str().unwrap(), "pipe name of {user:?}");
        }
        for case in fixture["unix"].as_array().unwrap() {
            let env = |name: &str| case["env"].get(name).and_then(|v| v.as_str()).map(str::to_owned);
            let user = case["user"].as_str().unwrap();
            assert_eq!(endpoint_for(false, user, &env), case["endpoint"].as_str().unwrap(), "{case}");
        }
        for case in fixture["windows"].as_array().unwrap() {
            let user = case["user"].as_str().unwrap();
            assert_eq!(endpoint_for(true, user, &|_| None), case["endpoint"].as_str().unwrap(), "{case}");
        }
    }

    #[test]
    fn the_current_user_has_a_name() {
        assert!(!current_user_name().is_empty());
    }
}
