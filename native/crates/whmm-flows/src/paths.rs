//! Node's `path` module for the flow nodes: `path.join` / `path.basename` with the platform's rules (win32 on
//! Windows, posix elsewhere), as the TypeScript ran them.

#[cfg(windows)]
const SEP: char = '\\';
#[cfg(not(windows))]
const SEP: char = '/';

fn is_sep(ch: char) -> bool {
    if cfg!(windows) {
        ch == '/' || ch == '\\'
    } else {
        ch == '/'
    }
}

/// `path.basename(path)`: the part after the last separator (trailing separators ignored).
pub fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(is_sep);
    let start = trimmed.rfind(is_sep).map_or(0, |index| index + 1);
    // win32: a drive prefix `C:` is not part of the name.
    let name = &trimmed[start..];
    if cfg!(windows) && start == 0 && name.len() >= 2 && name.as_bytes()[1] == b':' && name.as_bytes()[0].is_ascii_alphabetic() {
        return &name[2..];
    }
    name
}

/// `path.join(a, b)`: joined with the separator, then normalised (`.` and `..` resolved, repeated separators collapsed,
/// `/` turned into `\` on Windows).
pub fn join(left: &str, right: &str) -> String {
    if left.is_empty() && right.is_empty() {
        return ".".into();
    }
    let joined = match (left.is_empty(), right.is_empty()) {
        (true, _) => right.to_string(),
        (_, true) => left.to_string(),
        _ => format!("{left}{SEP}{right}"),
    };
    normalize(&joined)
}

/// `path.resolve(path)`: absolute, normalised, no trailing separator (a relative path is taken from the working folder).
pub fn resolve(path: &str) -> String {
    let normalized = normalize(path);
    let absolute = split_root(&normalized).0.ends_with(SEP);
    let full = if absolute {
        normalized
    } else {
        let cwd = std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default();
        join(&cwd, &normalized)
    };
    let root_len = split_root(&full).0.len();
    if full.len() > root_len && full.ends_with(SEP) {
        full[..full.len() - 1].to_string()
    } else {
        full
    }
}

fn normalize(path: &str) -> String {
    let unified: String = path.chars().map(|ch| if is_sep(ch) { SEP } else { ch }).collect();
    // The root: `\\server\share\`, `C:\`, `C:` or `\` (win32); `/` (posix).
    let (root, rest) = split_root(&unified);
    let absolute = root.ends_with(SEP);
    let mut parts: Vec<&str> = Vec::new();
    for segment in rest.split(SEP) {
        match segment {
            "" | "." => {}
            ".." => {
                if matches!(parts.last(), Some(last) if *last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let body = parts.join(&SEP.to_string());
    let trailing = rest.ends_with(SEP) && !body.is_empty();
    let mut out = format!("{root}{body}");
    if trailing {
        out.push(SEP);
    }
    if out.is_empty() {
        ".".into()
    } else {
        out
    }
}

#[cfg(windows)]
fn split_root(path: &str) -> (String, &str) {
    let bytes = path.as_bytes();
    if let Some(unc) = path.strip_prefix("\\\\") {
        // UNC: \\server\share\ is the root when both parts exist.
        let mut parts = unc.splitn(3, '\\');
        if let (Some(server), Some(share)) = (parts.next(), parts.next()) {
            if !server.is_empty() && !share.is_empty() {
                let root_len = 2 + server.len() + 1 + share.len();
                return (format!("{}\\", &path[..root_len]), &path[(root_len + 1).min(path.len())..]);
            }
        }
        return ("\\".into(), &path[1..]);
    }
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        if bytes.len() >= 3 && bytes[2] == b'\\' {
            return (path[..3].to_string(), &path[3..]);
        }
        return (path[..2].to_string(), &path[2..]);
    }
    if let Some(rest) = path.strip_prefix('\\') {
        return ("\\".into(), rest);
    }
    (String::new(), path)
}

#[cfg(not(windows))]
fn split_root(path: &str) -> (String, &str) {
    if let Some(rest) = path.strip_prefix('/') {
        ("/".into(), rest)
    } else {
        (String::new(), path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basename_takes_the_last_segment() {
        assert_eq!(basename("a/b/c.pack"), "c.pack");
        assert_eq!(basename("c.pack"), "c.pack");
        assert_eq!(basename("a/b/"), "b");
        assert_eq!(basename(""), "");
    }

    #[cfg(windows)]
    #[test]
    fn windows_join_normalises() {
        assert_eq!(join("C:\\game\\data", "db.pack"), "C:\\game\\data\\db.pack");
        assert_eq!(join("C:/game/data/", "db.pack"), "C:\\game\\data\\db.pack");
        assert_eq!(join("C:\\game\\data", "..\\x.pack"), "C:\\game\\x.pack");
        assert_eq!(join("C:\\game\\.\\data", "a\\\\b"), "C:\\game\\data\\a\\b");
        assert_eq!(join("\\\\srv\\share\\d", "x"), "\\\\srv\\share\\d\\x");
        assert_eq!(basename("C:\\mods\\a.pack"), "a.pack");
        assert_eq!(basename("C:a.pack"), "a.pack");
    }

    #[cfg(not(windows))]
    #[test]
    fn posix_join_normalises() {
        assert_eq!(join("/game/data", "db.pack"), "/game/data/db.pack");
        assert_eq!(join("/game/data/", "../x"), "/game/x");
    }
}
