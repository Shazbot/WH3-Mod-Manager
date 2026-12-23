//! The path rules on Unix: exact bytes, `/` the only separator (a backslash is an ordinary character). Units that are
//! not the exact UTF-16 form of a file name are refused: text made from a name that is not UTF-8 holds U+FFFD, which
//! could name another file.

use std::io;
use std::path::{Path, PathBuf};

use whmm_core::safe_delete::{self, RemoveError};

use super::{absolute, invalid, units};

const SEP: u16 = b'/' as u16;

#[cfg(test)]
thread_local! {
    /// A stand-in home folder, so no test ever aims a delete at the real one.
    pub(super) static TEST_HOME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn home_folders() -> Vec<PathBuf> {
    let homes = safe_delete::home_folders();
    #[cfg(test)]
    let homes: Vec<PathBuf> = homes.into_iter().chain(TEST_HOME.with(|home| home.borrow().clone())).collect();
    homes
}

/// Lossless or nothing.
fn decode(path: &[u16]) -> Option<String> {
    String::from_utf16(path).ok().filter(|text| !text.contains(['\0', '\u{FFFD}']))
}

pub(super) fn unusable_name(path: &[u16]) -> Option<&'static str> {
    decode(path).is_none().then_some("the name is not valid UTF-8, so it is left alone")
}

/// `.`, `..`, repeated and trailing slashes resolved by name. `None` for a relative or unusable path, and for a `..`
/// after a link: the system would go somewhere else there.
pub(super) fn resolve_absolute(path: &[u16]) -> Option<Vec<u16>> {
    let text = decode(path)?;
    if !text.starts_with('/') {
        return None;
    }
    let mut stack: Vec<&str> = Vec::new();
    for segment in text.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                let here = format!("/{}", stack.join("/"));
                if std::fs::symlink_metadata(here).is_ok_and(|metadata| metadata.is_symlink()) {
                    return None;
                }
                stack.pop();
            }
            _ => stack.push(segment),
        }
    }
    Some(units(&format!("/{}", stack.join("/"))))
}

/// The comparison form: resolved, case kept.
pub(super) fn norm(path: &[u16]) -> io::Result<Vec<u16>> {
    absolute(path)
}

pub(super) fn is_root(normalized: &[u16]) -> bool {
    normalized == [SEP]
}

/// `path.posix.dirname`.
pub(super) fn dirname(path: &[u16]) -> Vec<u16> {
    let rooted = path.first() == Some(&SEP);
    let mut end = None;
    let mut matched_slash = true;
    for index in (1..path.len()).rev() {
        if path[index] == SEP {
            if !matched_slash {
                end = Some(index);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end {
        Some(1) if rooted => vec![SEP, SEP],
        Some(end) => path[..end].to_vec(),
        None => vec![if rooted { SEP } else { b'.' as u16 }],
    }
}

/// `path.posix.basename`.
pub(super) fn basename(path: &[u16]) -> Vec<u16> {
    let end = path.iter().rposition(|&unit| unit != SEP).map_or(0, |index| index + 1);
    let begin = path[..end].iter().rposition(|&unit| unit == SEP).map_or(0, |index| index + 1);
    path[begin..end].to_vec()
}

pub(super) fn join_name(base: &[u16], name: &[u16]) -> io::Result<Vec<u16>> {
    let mut text = base.to_vec();
    text.push(SEP);
    text.extend_from_slice(name);
    resolve_absolute(&text).ok_or_else(|| invalid("the path is not absolute"))
}

/// `path.posix.resolve(base, target)` for an absolute `base`.
pub(super) fn resolve_against(base: &[u16], target: &[u16]) -> Option<Vec<u16>> {
    match target.first() {
        None => None,
        Some(&SEP) => resolve_absolute(target),
        Some(_) => {
            let mut text = base.to_vec();
            text.push(SEP);
            text.extend_from_slice(target);
            resolve_absolute(&text)
        }
    }
}

/// The resolved `target` is a home folder, one of `folders`, or holds one of them.
pub(super) fn is_protected(target: &[u16], folders: &[PathBuf]) -> bool {
    let Some(text) = decode(target) else { return true };
    let mut protected = home_folders();
    protected.extend_from_slice(folders);
    safe_delete::check_not_protected(Path::new(&text), &protected).is_err()
}

/// [`safe_delete::remove_tree`] keeping `folders` and the home folders.
pub(super) fn remove_tree(path: &Path, mut folders: Vec<PathBuf>) -> Result<(), RemoveError> {
    folders.extend(home_folders());
    safe_delete::remove_tree(path, &folders)
}
