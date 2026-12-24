// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Shared helpers for the S24 fixture replays (test/fixtures/s24*Golden.json): content specs, temp trees, mtimes and
//! `$ROOT` path normalisation, mirroring test/helpers/s24Freeze/common.ts.
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;

pub(crate) struct TempRoot(pub PathBuf);

impl TempRoot {
    pub fn new(tag: &str) -> Self {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "whmm-s24-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    /// A root-relative forward-slash path.
    pub fn join(&self, relative: &str) -> PathBuf {
        let mut path = self.0.clone();
        for part in relative.split('/').filter(|part| !part.is_empty()) {
            path.push(part);
        }
        path
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn base64_decode(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for byte in text.bytes().filter(|byte| *byte != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("bad base64"),
        };
        buffer = buffer << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    out
}

/// A fixture content spec: a string, `{repeat, count}`, `{base64}` or `{concat: [...]}`.
pub(crate) fn materialize(spec: &Value) -> Vec<u8> {
    match spec {
        Value::String(text) => text.clone().into_bytes(),
        Value::Object(object) if object.contains_key("repeat") => {
            object["repeat"].as_str().unwrap().repeat(object["count"].as_u64().unwrap() as usize).into_bytes()
        }
        Value::Object(object) if object.contains_key("base64") => base64_decode(object["base64"].as_str().unwrap()),
        Value::Object(object) if object.contains_key("concat") => {
            object["concat"].as_array().unwrap().iter().flat_map(materialize).collect()
        }
        other => panic!("unsupported content spec {other}"),
    }
}

pub(crate) fn set_mtime_ms(path: &Path, ms: f64) {
    let file = OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_millis(ms as u64)).unwrap();
}

/// Writes `content` at a root-relative path (creating folders) and applies `mtime_ms` when given.
pub(crate) fn write_file(root: &Path, relative: &str, content: &Value, mtime_ms: Option<f64>) {
    let mut path = root.to_path_buf();
    for part in relative.split('/').filter(|part| !part.is_empty()) {
        path.push(part);
    }
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, materialize(content)).unwrap();
    if let Some(ms) = mtime_ms {
        set_mtime_ms(&path, ms);
    }
}

pub(crate) fn make_dirs(root: &Path, dirs: &Value) {
    for dir in dirs.as_array().into_iter().flatten() {
        fs::create_dir_all(root.join(dir.as_str().unwrap().replace('/', std::path::MAIN_SEPARATOR_STR))).unwrap();
    }
}

/// Replaces the temp root with `$ROOT` and makes separators forward slashes (whole text).
pub(crate) fn normalize_root(value: &str, root: &Path) -> String {
    value.replace(root.to_string_lossy().as_ref(), "$ROOT").replace('\\', "/")
}

/// Like [`normalize_root`] but only touches the path that starts at the root (up to whitespace or a quote).
pub(crate) fn normalize_root_paths(value: &str, root: &Path) -> String {
    let root = root.to_string_lossy();
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find(root.as_ref()) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail.find(|c: char| c.is_whitespace() || c == '\'' || c == '"').unwrap_or(tail.len());
        out.push_str(&tail[..end].replacen(root.as_ref(), "$ROOT", 1).replace('\\', "/"));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn approx(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

