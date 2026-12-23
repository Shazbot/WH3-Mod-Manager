//! Node's `path.win32` for absolute paths, on UTF-16 units. Comparison is case-insensitive.
use std::io;

use super::{absolute, js_lower, units};

const SEP: u16 = b'\\' as u16;

fn is_sep(unit: u16) -> bool {
    unit == SEP || unit == b'/' as u16
}

fn is_drive_letter(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_alphabetic())
}

/// `(device, root end, absolute)` exactly as `path.win32.resolve` reads the start of a path.
fn parse_root(p: &[u16]) -> (Vec<u16>, usize, bool) {
    let len = p.len();
    let mut device = Vec::new();
    let mut root_end = 0;
    let mut absolute = false;
    if len == 0 {
        return (device, 0, false);
    }
    let first = p[0];
    if len == 1 {
        if is_sep(first) {
            root_end = 1;
            absolute = true;
        }
    } else if is_sep(first) {
        absolute = true;
        if is_sep(p[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_sep(p[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = &p[last..j];
                last = j;
                while j < len && is_sep(p[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_sep(p[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        device.extend([SEP, SEP]);
                        device.extend_from_slice(first_part);
                        device.push(SEP);
                        device.extend_from_slice(&p[last..j]);
                        root_end = j;
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if is_drive_letter(first) && p[1] == b':' as u16 {
        device.extend_from_slice(&p[..2]);
        root_end = 2;
        if len > 2 && is_sep(p[2]) {
            absolute = true;
            root_end = 3;
        }
    }
    (device, root_end, absolute)
}

/// `path.win32.resolve(p)` for an absolute `p` (`C:\...` or `\\server\share\...`), case kept; `None` when `p` would be
/// resolved against the cwd or a drive's cwd.
pub(super) fn resolve_absolute(p: &[u16]) -> Option<Vec<u16>> {
    let (device, root_end, absolute) = parse_root(p);
    if device.is_empty() || !absolute {
        return None;
    }
    let mut stack: Vec<&[u16]> = Vec::new();
    for segment in p[root_end..].split(|&unit| is_sep(unit)) {
        if segment.is_empty() || segment == [b'.' as u16] {
            continue;
        }
        if segment == [b'.' as u16, b'.' as u16] {
            stack.pop();
        } else {
            stack.push(segment);
        }
    }
    let mut out = device;
    out.push(SEP);
    for (index, segment) in stack.iter().enumerate() {
        if index > 0 {
            out.push(SEP);
        }
        out.extend_from_slice(segment);
    }
    Some(out)
}

/// `normalizePathForCompare`: `\\?\` and `\\?\UNC\` stripped, resolved, lower case. A resolved path only ends with a
/// separator when it is a root.
pub(super) fn norm(p: &[u16]) -> io::Result<Vec<u16>> {
    let unc_prefix = units("\\\\?\\UNC\\");
    let verbatim_prefix = units("\\\\?\\");
    let stripped: Vec<u16> = if p.starts_with(&unc_prefix) {
        let mut text = vec![SEP, SEP];
        text.extend_from_slice(&p[unc_prefix.len()..]);
        text
    } else if p.starts_with(&verbatim_prefix) {
        p[verbatim_prefix.len()..].to_vec()
    } else {
        p.to_vec()
    };
    Ok(js_lower(&absolute(&stripped)?))
}

pub(super) fn is_root(normalized: &[u16]) -> bool {
    normalized.last() == Some(&SEP)
}

/// `path.win32.dirname`.
pub(super) fn dirname(p: &[u16]) -> Vec<u16> {
    let len = p.len();
    let dot = vec![b'.' as u16];
    if len == 0 {
        return dot;
    }
    let first = p[0];
    if len == 1 {
        return if is_sep(first) { p.to_vec() } else { dot };
    }
    let mut root_end: Option<usize> = None;
    let mut offset = 0;
    if is_sep(first) {
        root_end = Some(1);
        offset = 1;
        if is_sep(p[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_sep(p[j]) {
                j += 1;
            }
            if j < len && j != last {
                last = j;
                while j < len && is_sep(p[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_sep(p[j]) {
                        j += 1;
                    }
                    if j == len {
                        return p.to_vec();
                    }
                    if j != last {
                        root_end = Some(j + 1);
                        offset = j + 1;
                    }
                }
            }
        }
    } else if is_drive_letter(first) && p[1] == b':' as u16 {
        let end = if len > 2 && is_sep(p[2]) { 3 } else { 2 };
        root_end = Some(end);
        offset = end;
    }
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for index in (offset..len).rev() {
        if is_sep(p[index]) {
            if !matched_slash {
                end = Some(index);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end.or(root_end) {
        Some(end) => p[..end].to_vec(),
        None => dot,
    }
}

/// `path.win32.basename`.
pub(super) fn basename(p: &[u16]) -> Vec<u16> {
    let mut start = 0;
    if p.len() >= 2 && is_drive_letter(p[0]) && p[1] == b':' as u16 {
        start = 2;
    }
    let mut end = p.len();
    while end > start && is_sep(p[end - 1]) {
        end -= 1;
    }
    let begin = p[start..end].iter().rposition(|&unit| is_sep(unit)).map_or(start, |index| start + index + 1);
    p[begin..end].to_vec()
}

/// `path.join(base, name)` for an absolute `base` and a plain `name`, case kept.
pub(super) fn join_name(base: &[u16], name: &[u16]) -> io::Result<Vec<u16>> {
    let mut text = base.to_vec();
    text.push(SEP);
    text.extend_from_slice(name);
    absolute(&text)
}

/// `path.win32.resolve(base, target)` for an absolute `base`; `None` when the answer would depend on a drive's cwd.
pub(super) fn resolve_against(base: &[u16], target: &[u16]) -> Option<Vec<u16>> {
    let (device, _, rooted) = parse_root(target);
    if !device.is_empty() && rooted {
        return resolve_absolute(target);
    }
    let (base_device, _, _) = parse_root(base);
    let mut text = Vec::new();
    if !device.is_empty() {
        // `C:foo`: relative to that drive's cwd, which is only known when it is the base's own drive.
        if js_lower(&device) != js_lower(&base_device) {
            return None;
        }
        text.extend_from_slice(base);
        text.push(SEP);
        text.extend_from_slice(&target[device.len()..]);
    } else if rooted {
        // a rooted path without a drive: the base's drive (or share) with a new root.
        text.extend_from_slice(&base_device);
        text.extend_from_slice(target);
    } else {
        text.extend_from_slice(base);
        text.push(SEP);
        text.extend_from_slice(target);
    }
    resolve_absolute(&text)
}

/// Every UTF-16 text is a path on Windows.
pub(super) fn unusable_name(_path: &[u16]) -> Option<&'static str> {
    None
}
