//! A port of the parts of Node's `path.win32` the manager needs, checked against Node 24 (Electron 45's runtime) on the
//! cases of audit parts 8 and 9: `normalize` (the initializer's pack state key), and `resolve` + `relative` +
//! `isAbsolute` (the preview traversal guard). Everything works on UTF-16 code units, because Node indexes strings that
//! way.
//!
//! Not ported: the reserved device names Node 24 treats specially in `normalize` (`NUL:`, `COM1:` ... as the start of a
//! path, and `\\?\COM1:`). The manager only compares absolute drive or UNC paths, which never start that way.
use super::js::js_trim;

type Units = Vec<u16>;

const BACKSLASH: u16 = b'\\' as u16;
const SLASH: u16 = b'/' as u16;
const DOT: u16 = b'.' as u16;
const COLON: u16 = b':' as u16;

fn units(text: &str) -> Units {
    text.encode_utf16().collect()
}

fn text(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

fn is_separator(code: u16) -> bool {
    code == BACKSLASH || code == SLASH
}

fn is_device_root(code: u16) -> bool {
    (b'A' as u16..=b'Z' as u16).contains(&code) || (b'a' as u16..=b'z' as u16).contains(&code)
}

fn lower(units: &[u16]) -> Units {
    units_of(&text(units).to_lowercase())
}

fn units_of(text: &str) -> Units {
    units(text)
}

fn at(units: &[u16], index: usize) -> Option<u16> {
    units.get(index).copied()
}

fn last_index_of(units: &[u16], code: u16) -> Option<usize> {
    units.iter().rposition(|unit| *unit == code)
}

/// `normalizeString(path, allowAboveRoot, '\\', isPathSeparator)`.
fn normalize_string(path: &[u16], allow_above_root: bool) -> Units {
    let mut res: Units = Vec::new();
    let mut last_segment_length: isize = 0;
    let mut last_slash: isize = -1;
    let mut dots: i32 = 0;
    let mut code: u16 = 0;
    for i in 0..=path.len() {
        if i < path.len() {
            code = path[i];
        } else if is_separator(code) {
            break;
        } else {
            code = SLASH;
        }
        if is_separator(code) {
            if last_slash == i as isize - 1 || dots == 1 {
                // noop
            } else if dots == 2 {
                let ends_with_dots =
                    res.len() >= 2 && res[res.len() - 1] == DOT && res[res.len() - 2] == DOT;
                if res.len() < 2 || last_segment_length != 2 || !ends_with_dots {
                    if res.len() > 2 {
                        match last_index_of(&res, BACKSLASH) {
                            None => {
                                res.clear();
                                last_segment_length = 0;
                            }
                            Some(position) => {
                                res.truncate(position);
                                let previous = last_index_of(&res, BACKSLASH).map_or(-1, |p| p as isize);
                                last_segment_length = res.len() as isize - 1 - previous;
                            }
                        }
                        last_slash = i as isize;
                        dots = 0;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        last_segment_length = 0;
                        last_slash = i as isize;
                        dots = 0;
                        continue;
                    }
                }
                if allow_above_root {
                    if !res.is_empty() {
                        res.push(BACKSLASH);
                    }
                    res.extend([DOT, DOT]);
                    last_segment_length = 2;
                }
            } else {
                let segment = &path[(last_slash + 1) as usize..i];
                if !res.is_empty() {
                    res.push(BACKSLASH);
                    res.extend_from_slice(segment);
                } else {
                    res = segment.to_vec();
                }
                last_segment_length = i as isize - last_slash - 1;
            }
            last_slash = i as isize;
            dots = 0;
        } else if code == DOT && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
    }
    res
}

/// `path.win32.normalize`.
pub(crate) fn normalize(path: &str) -> String {
    let path = units(path);
    let len = path.len();
    if len == 0 {
        return ".".to_string();
    }
    let code = path[0];
    if len == 1 {
        return if code == SLASH { "\\".to_string() } else { text(&path) };
    }
    let mut root_end = 0usize;
    let mut device: Option<Units> = None;
    let mut is_absolute = false;

    if is_separator(code) {
        is_absolute = true;
        if is_separator(path[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_separator(path[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = path[last..j].to_vec();
                last = j;
                while j < len && is_separator(path[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_separator(path[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        if first_part == [DOT] || first_part == [b'?' as u16] {
                            let mut root = vec![BACKSLASH, BACKSLASH];
                            root.extend_from_slice(&first_part);
                            device = Some(root);
                            root_end = 4;
                        } else if j == len {
                            let mut out = vec![BACKSLASH, BACKSLASH];
                            out.extend_from_slice(&first_part);
                            out.push(BACKSLASH);
                            out.extend_from_slice(&path[last..]);
                            out.push(BACKSLASH);
                            return text(&out);
                        } else {
                            let mut root = vec![BACKSLASH, BACKSLASH];
                            root.extend_from_slice(&first_part);
                            root.push(BACKSLASH);
                            root.extend_from_slice(&path[last..j]);
                            device = Some(root);
                            root_end = j;
                        }
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if let Some(colon) = path.iter().position(|unit| *unit == COLON) {
        if colon > 0 && is_device_root(code) && colon == 1 {
            device = Some(path[..2].to_vec());
            root_end = 2;
            if len > 2 && is_separator(path[2]) {
                is_absolute = true;
                root_end = 3;
            }
        }
    }

    let mut tail = if root_end < len {
        normalize_string(&path[root_end..], !is_absolute)
    } else {
        Vec::new()
    };
    if tail.is_empty() && !is_absolute {
        tail = vec![DOT];
    }
    if !tail.is_empty() && is_separator(path[len - 1]) {
        tail.push(BACKSLASH);
    }
    if !is_absolute && device.is_none() && path.contains(&COLON) {
        // CVE-2024-36139: the tail must not become something Windows reads as a drive path.
        if tail.len() >= 2 && is_device_root(tail[0]) && tail[1] == COLON {
            return format!(".\\{}", text(&tail));
        }
        let mut index = path.iter().position(|unit| *unit == COLON);
        while let Some(position) = index {
            if position == len - 1 || at(&path, position + 1).is_some_and(is_separator) {
                return format!(".\\{}", text(&tail));
            }
            index = path[position + 1..]
                .iter()
                .position(|unit| *unit == COLON)
                .map(|offset| position + 1 + offset);
        }
    }
    match device {
        None => {
            if is_absolute {
                format!("\\{}", text(&tail))
            } else {
                text(&tail)
            }
        }
        Some(device) => {
            if is_absolute {
                format!("{}\\{}", text(&device), text(&tail))
            } else {
                format!("{}{}", text(&device), text(&tail))
            }
        }
    }
}

/// `path.win32.isAbsolute`.
pub(crate) fn is_absolute(path: &str) -> bool {
    let path = units(path);
    let Some(&code) = path.first() else {
        return false;
    };
    is_separator(code)
        || (path.len() > 2 && is_device_root(code) && path[1] == COLON && is_separator(path[2]))
}

/// `path.win32.resolve(...args)`; `cwd` stands for `process.cwd()` (the per-drive `=C:` variables are not read: a drive
/// relative path on another drive than the first absolute argument never ends up under it either way).
pub(crate) fn resolve(args: &[&str], cwd: &str) -> String {
    let mut resolved_device: Units = Vec::new();
    let mut resolved_tail: Units = Vec::new();
    let mut resolved_absolute = false;

    for i in (-1..args.len() as isize).rev() {
        let path: Units;
        if i >= 0 {
            let argument = args[i as usize];
            if argument.is_empty() {
                continue;
            }
            path = units(argument);
        } else if resolved_device.is_empty() {
            path = units(cwd);
            if args.is_empty()
                || (args.len() == 1 && (args[0].is_empty() || args[0] == ".") && path.first().is_some_and(|c| is_separator(*c)))
            {
                return text(&path).replace('/', "\\");
            }
        } else {
            let mut candidate = units(cwd);
            let device_text = lower(&resolved_device);
            if lower(&candidate[..candidate.len().min(2)]) != device_text && at(&candidate, 2) == Some(BACKSLASH) {
                candidate = resolved_device.clone();
                candidate.push(BACKSLASH);
            }
            path = candidate;
        }

        let len = path.len();
        let mut root_end = 0usize;
        let mut device: Units = Vec::new();
        let mut is_absolute = false;
        let code = path.first().copied().unwrap_or(0);

        if len == 1 {
            if is_separator(code) {
                root_end = 1;
                is_absolute = true;
            }
        } else if is_separator(code) {
            is_absolute = true;
            if is_separator(path[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_separator(path[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    let first_part = path[last..j].to_vec();
                    last = j;
                    while j < len && is_separator(path[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_separator(path[j]) {
                            j += 1;
                        }
                        if j == len || j != last {
                            if first_part != [DOT] && first_part != [b'?' as u16] {
                                device = vec![BACKSLASH, BACKSLASH];
                                device.extend_from_slice(&first_part);
                                device.push(BACKSLASH);
                                device.extend_from_slice(&path[last..j]);
                                root_end = j;
                            } else {
                                device = vec![BACKSLASH, BACKSLASH];
                                device.extend_from_slice(&first_part);
                                root_end = 4;
                            }
                        }
                    }
                }
            } else {
                root_end = 1;
            }
        } else if is_device_root(code) && at(&path, 1) == Some(COLON) {
            device = path[..2].to_vec();
            root_end = 2;
            if len > 2 && is_separator(path[2]) {
                is_absolute = true;
                root_end = 3;
            }
        }

        if !device.is_empty() {
            if !resolved_device.is_empty() {
                if lower(&device) != lower(&resolved_device) {
                    continue;
                }
            } else {
                resolved_device = device;
            }
        }

        if resolved_absolute {
            if !resolved_device.is_empty() {
                break;
            }
        } else {
            let mut tail = path[root_end.min(len)..].to_vec();
            tail.push(BACKSLASH);
            tail.extend_from_slice(&resolved_tail);
            resolved_tail = tail;
            resolved_absolute = is_absolute;
            if is_absolute && !resolved_device.is_empty() {
                break;
            }
        }
    }

    let tail = normalize_string(&resolved_tail, !resolved_absolute);
    if resolved_absolute {
        format!("{}\\{}", text(&resolved_device), text(&tail))
    } else {
        let joined = format!("{}{}", text(&resolved_device), text(&tail));
        if joined.is_empty() {
            ".".to_string()
        } else {
            joined
        }
    }
}

/// `path.win32.relative(from, to)`.
pub(crate) fn relative(from: &str, to: &str, cwd: &str) -> String {
    if from == to {
        return String::new();
    }
    let from_orig = resolve(&[from], cwd);
    let to_orig = resolve(&[to], cwd);
    if from_orig == to_orig {
        return String::new();
    }
    let from_lower = from_orig.to_lowercase();
    let to_lower = to_orig.to_lowercase();
    if from_lower == to_lower {
        return String::new();
    }
    let (from_orig_u, to_orig_u) = (units(&from_orig), units(&to_orig));
    let (from_u, to_u) = (units(&from_lower), units(&to_lower));

    if from_orig_u.len() != from_u.len() || to_orig_u.len() != to_u.len() {
        let mut from_split: Vec<&str> = from_orig.split('\\').collect();
        let mut to_split: Vec<&str> = to_orig.split('\\').collect();
        if from_split.last() == Some(&"") {
            from_split.pop();
        }
        if to_split.last() == Some(&"") {
            to_split.pop();
        }
        let (from_len, to_len) = (from_split.len(), to_split.len());
        let length = from_len.min(to_len);
        let mut i = 0;
        while i < length {
            if from_split[i].to_lowercase() != to_split[i].to_lowercase() {
                break;
            }
            i += 1;
        }
        if i == 0 {
            return to_orig;
        } else if i == length {
            if to_len > length {
                return to_split[i..].join("\\");
            }
            if from_len > length {
                return format!("{}..", "..\\".repeat(from_len - 1 - i));
            }
            return String::new();
        }
        return format!("{}{}", "..\\".repeat(from_len - i), to_split[i..].join("\\"));
    }

    let (from, to) = (from_u, to_u);
    let mut from_start = 0;
    while from_start < from.len() && from[from_start] == BACKSLASH {
        from_start += 1;
    }
    let mut from_end = from.len();
    while from_end > from_start + 1 && from[from_end - 1] == BACKSLASH {
        from_end -= 1;
    }
    let from_len = from_end - from_start;

    let mut to_start = 0;
    while to_start < to.len() && to[to_start] == BACKSLASH {
        to_start += 1;
    }
    let mut to_end = to.len();
    while to_end > to_start + 1 && to[to_end - 1] == BACKSLASH {
        to_end -= 1;
    }
    let to_len = to_end - to_start;

    let length = from_len.min(to_len);
    let mut last_common_sep: isize = -1;
    let mut i = 0;
    while i < length {
        let from_code = from[from_start + i];
        if from_code != to[to_start + i] {
            break;
        } else if from_code == BACKSLASH {
            last_common_sep = i as isize;
        }
        i += 1;
    }

    if i != length {
        if last_common_sep == -1 {
            return to_orig;
        }
    } else {
        if to_len > length {
            if to[to_start + i] == BACKSLASH {
                return text(&to_orig_u[to_start + i + 1..]);
            }
            if i == 2 {
                return text(&to_orig_u[to_start + i..]);
            }
        }
        if from_len > length {
            if from[from_start + i] == BACKSLASH {
                last_common_sep = i as isize;
            } else if i == 2 {
                last_common_sep = 3;
            }
        }
        if last_common_sep == -1 {
            last_common_sep = 0;
        }
    }

    let mut out = String::new();
    let mut index = from_start as isize + last_common_sep + 1;
    while index <= from_end as isize {
        if index as usize == from_end || from[index as usize] == BACKSLASH {
            out.push_str(if out.is_empty() { ".." } else { "\\.." });
        }
        index += 1;
    }
    let mut to_start = (to_start as isize + last_common_sep) as usize;
    if !out.is_empty() {
        return format!("{out}{}", text(&to_orig_u[to_start.min(to_end)..to_end]));
    }
    if to_orig_u.get(to_start) == Some(&BACKSLASH) {
        to_start += 1;
    }
    text(&to_orig_u[to_start.min(to_end)..to_end])
}

/// `packPathKey`: the identity of a physical pack on Windows, compared as strings.
pub(crate) fn pack_path_key(path: &str) -> String {
    normalize(path).to_lowercase()
}

/// `deduplicateWh3AssetHostPackPaths`: scans from the end, trims, skips empty entries and keeps the last occurrence of
/// every key (the highest priority), in the original relative order.
pub(crate) fn dedupe_pack_paths(pack_paths: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut reversed = Vec::new();
    for path in pack_paths.iter().rev() {
        let path = js_trim(path);
        if path.is_empty() {
            continue;
        }
        if seen.insert(pack_path_key(path)) {
            reversed.push(path.to_string());
        }
    }
    reversed.reverse();
    reversed
}

/// `packStateKey`.
pub(crate) fn pack_state_key(pack_paths: &[String], output_root: &str, cache_path: Option<&str>) -> String {
    let cache = cache_path.filter(|path| !path.is_empty()).map(pack_path_key).unwrap_or_default();
    let packs: Vec<String> = pack_paths.iter().map(|path| pack_path_key(path)).collect();
    format!("{}\n{}\n{}", pack_path_key(output_root), cache, packs.join("\n"))
}

/// `resolvePreviewFile` with `path.win32` semantics (`root` is the registered preview directory).
pub(crate) fn resolve_preview_file(root: &str, segments: &[String], cwd: &str) -> Option<String> {
    if segments.is_empty() || segments.iter().any(|segment| segment.is_empty() || segment == "." || segment == "..") {
        return None;
    }
    let mut args: Vec<&str> = vec![root];
    args.extend(segments.iter().map(String::as_str));
    let candidate = resolve(&args, cwd);
    let relative = relative(root, &candidate, cwd);
    if relative.is_empty() || relative.starts_with("..") || is_absolute(&relative) {
        return None;
    }
    Some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CWD: &str = "C:\\Windows";

    /// Every case of audit part 9, plus more; the expected values were produced by `path.win32.normalize` of Node 24.14.
    const NORMALIZE_CASES: &[(&str, &str)] = &include!("win32_normalize_cases.in");

    #[test]
    fn normalize_matches_node() {
        for (input, expected) in NORMALIZE_CASES {
            assert_eq!(normalize(input), *expected, "normalize({input:?})");
        }
    }

    #[test]
    fn audit_part_9_cases() {
        for (input, expected) in [
            ("C:/a/b.pack", "C:\\a\\b.pack"),
            ("C:\\a\\\\b.pack", "C:\\a\\b.pack"),
            ("C:\\a\\.\\b", "C:\\a\\b"),
            ("C:\\a\\x\\..\\b", "C:\\a\\b"),
            ("C:\\a\\b\\", "C:\\a\\b\\"),
            ("C:\\a\\..\\..\\b", "C:\\b"),
            ("C:\\..\\x", "C:\\x"),
            ("..\\a", "..\\a"),
            ("a/b/../../..", ".."),
            ("", "."),
            ("C:", "C:."),
            ("C:a\\b", "C:a\\b"),
            ("/a/b", "\\a\\b"),
            ("\\\\srv\\sh\\a\\..\\b", "\\\\srv\\sh\\b"),
            ("//srv/sh/b", "\\\\srv\\sh\\b"),
            ("\\\\srv\\sh\\..\\..\\x", "\\\\srv\\sh\\x"),
            ("\\\\?\\C:\\a\\.\\b", "\\\\?\\C:\\a\\b"),
            ("\\\\.\\pipe\\x", "\\\\.\\pipe\\x"),
            ("C:\\a\\b.", "C:\\a\\b."),
        ] {
            assert_eq!(normalize(input), expected, "normalize({input:?})");
        }
        // Case is only folded by the key, with full Unicode lower-casing.
        assert_eq!(pack_path_key("C:/Packs/A.PACK"), "c:\\packs\\a.pack");
        assert_eq!(pack_path_key("\u{130}.pack"), "i\u{307}.pack");
        assert_eq!(pack_path_key("\u{3a3}"), "\u{3c3}");
    }

    #[test]
    fn dedupe_keeps_the_last_occurrence_in_order() {
        let list = |items: &[&str]| items.iter().map(|item| item.to_string()).collect::<Vec<_>>();
        assert_eq!(
            dedupe_pack_paths(&list(&["C:\\a.pack", " ", "C:\\B.pack", "c:/a.pack", "C:\\b.pack ", ""])),
            list(&["c:/a.pack", "C:\\b.pack"])
        );
        assert!(dedupe_pack_paths(&list(&["", "  "])).is_empty());
    }

    #[test]
    fn state_key_joins_root_cache_and_packs() {
        let packs = vec!["C:/a.pack".to_string(), "D:\\B.pack".to_string()];
        assert_eq!(
            pack_state_key(&packs, "C:/Out/", Some("C:\\Cache\\v.bin")),
            "c:\\out\\\nc:\\cache\\v.bin\nc:\\a.pack\nd:\\b.pack"
        );
        assert_eq!(pack_state_key(&packs, "C:/Out/", None), "c:\\out\\\n\nc:\\a.pack\nd:\\b.pack");
        assert_eq!(pack_state_key(&packs, "C:/Out/", Some("")), pack_state_key(&packs, "C:/Out/", None));
    }

    /// Windows accept/reject of `resolvePreviewFile` for every measured case of audit part 8; `Some` is the accepted
    /// candidate, `None` a rejection (404).
    #[test]
    fn preview_guard_matches_node_on_windows() {
        let root = "C:\\u\\model-previews\\id";
        let inside = |tail: &str| Some(format!("{root}\\{tail}"));
        let cases: Vec<(Vec<&str>, Option<String>)> = vec![
            (vec!["model.glb"], inside("model.glb")),
            (vec!["sub", "c.png"], inside("sub\\c.png")),
            (vec!["a\\b.png"], inside("a\\b.png")),
            (vec!["a/b.bin"], inside("a\\b.bin")),
            (vec!["sub/c.png"], inside("sub\\c.png")),
            (vec!["sub\\c.png"], inside("sub\\c.png")),
            (vec!["sub/../model.glb"], inside("model.glb")),
            (vec!["sub\\..\\model.glb"], inside("model.glb")),
            (vec!["a\\..\\..\\x"], None),
            (vec!["..\\x"], None),
            (vec!["..\\model.glb"], None),
            (vec!["../model.glb"], None),
            (vec!["sub\\..\\..\\x"], None),
            (vec!["C:\\Windows\\win.ini"], None),
            (vec!["C:"], None),
            (vec!["D:x"], None),
            (vec!["\\\\srv\\sh\\x"], None),
            (vec!["\\model.glb"], None),
            (vec!["/model.glb"], None),
            (vec!["/etc/passwd"], None),
            (vec!["C:foo"], inside("foo")),
            (vec!["sub\\"], inside("sub")),
            (vec!["model.glb "], inside("model.glb ")),
            (vec!["model.glb."], inside("model.glb.")),
            (vec!["con"], inside("con")),
            (vec!["nul.glb"], inside("nul.glb")),
            (vec!["a\0b"], inside("a\0b")),
            (vec!["..a.bin"], None),
            (vec![], None),
            (vec![""], None),
            (vec!["."], None),
            (vec![".."], None),
            (vec!["a", ""], None),
            (vec!["", "a"], None),
        ];
        for (segments, expected) in cases {
            let segments: Vec<String> = segments.iter().map(|segment| segment.to_string()).collect();
            assert_eq!(resolve_preview_file(root, &segments, CWD), expected, "{segments:?}");
        }
    }

    /// 575 generated (root, segments) pairs with the result of Node 24.14's `resolvePreviewFile` logic on Windows.
    fn guard_cases() -> Vec<(&'static str, Vec<&'static str>, Option<&'static str>)> {
        include!("win32_guard_cases.in")
    }

    #[test]
    fn preview_guard_matches_node_on_generated_cases() {
        let cases = guard_cases();
        let mut accepted = 0;
        for (root, segments, expected) in &cases {
            let segments: Vec<String> = segments.iter().map(|segment| segment.to_string()).collect();
            let actual = resolve_preview_file(root, &segments, CWD);
            assert_eq!(actual.as_deref(), *expected, "{root:?} {segments:?}");
            accepted += usize::from(actual.is_some());
        }
        assert!(accepted > 100 && accepted < cases.len());
    }

    #[test]
    fn resolve_and_relative_follow_node() {
        assert_eq!(resolve(&["C:\\a", "..\\b", "c"], CWD), "C:\\b\\c");
        assert_eq!(resolve(&["C:\\a", "D:x"], CWD), "D:\\x");
        assert_eq!(resolve(&["C:\\a", "\\x"], CWD), "C:\\x");
        assert_eq!(resolve(&["C:\\a", "C:b"], CWD), "C:\\a\\b");
        assert_eq!(resolve(&["a", "b"], CWD), "C:\\Windows\\a\\b");
        assert_eq!(relative("C:\\a\\b", "C:\\a\\b\\c\\d", CWD), "c\\d");
        assert_eq!(relative("C:\\a\\b", "C:\\a\\x", CWD), "..\\x");
        assert_eq!(relative("C:\\a", "D:\\a", CWD), "D:\\a");
        assert_eq!(relative("C:\\A\\B", "c:\\a\\b\\c", CWD), "c");
        assert_eq!(relative("C:\\", "C:\\foo", CWD), "foo");
        assert!(is_absolute("C:\\x") && is_absolute("\\x") && !is_absolute("C:x") && !is_absolute("a\\b"));
    }
}
