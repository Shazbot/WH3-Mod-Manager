// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Shared helpers of the golden replays whose inputs a TypeScript helper built and `test/helpers/rustGoldenInputs.ts`
//! froze under `test/fixtures/goldenInputs/<group>`: a temp copy of the world, the portable spelling of its paths and the
//! order-sensitive comparison of answers.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::UNIX_EPOCH;

use whmm_core::json::{Json, JsonObject};

use crate::parity_support::{difference, files_below, fixtures_root, parse_json};

pub(crate) fn golden_text(name: &str) -> String {
    let path = fixtures_root().join(name);
    std::fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

pub(crate) fn golden(name: &str) -> Json {
    Json::parse(&golden_text(name)).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// A group's frozen world copied to a fresh temp folder (removed on drop), and its `inputs.json`.
pub(crate) struct World {
    pub root: PathBuf,
    pub inputs: Json,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl World {
    pub fn load(group: &str) -> World {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let source = fixtures_root().join("goldenInputs").join(group);
        let root = std::env::temp_dir().join(format!("whmm-golden-{group}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for file in files_below(&source) {
            let target = root.join(&file);
            std::fs::create_dir_all(target.parent().unwrap()).unwrap();
            std::fs::copy(source.join(&file), target).unwrap();
        }
        let inputs = Json::parse(&std::fs::read_to_string(root.join("inputs.json")).unwrap()).unwrap();
        World { root, inputs }
    }

    pub fn root_text(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    pub fn path(&self, relative: &str) -> String {
        relative.split('/').fold(self.root.clone(), |path, part| path.join(part)).to_string_lossy().into_owned()
    }

    /// The value with `ROOT/...` as real paths, and `lastChangedLocal` of a mod as its file's modification time.
    pub fn real(&self, value: &Json) -> Json {
        match value {
            Json::Str(text) => Json::Str(match text.strip_prefix("ROOT/") {
                Some(rest) => self.path(rest),
                None if text == "ROOT" => self.root_text(),
                None => text.clone(),
            }),
            Json::Arr(items) => Json::Arr(items.iter().map(|item| self.real(item)).collect()),
            Json::Obj(fields) => {
                let mut out = JsonObject::new();
                for (key, item) in fields.iter() {
                    out.insert(key.clone(), self.real(item));
                }
                if out.contains_key("lastChangedLocal") {
                    if let Some(path) = out.get("path").and_then(Json::as_str) {
                        let modified = std::fs::metadata(path).unwrap().modified().unwrap();
                        let millis = modified.duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0;
                        out.insert("lastChangedLocal", Json::Num(millis));
                    }
                }
                Json::Obj(out)
            }
            other => other.clone(),
        }
    }

    /// `input(a.b)` of `inputs.json`, with real paths, as JSON text.
    pub fn arg(&self, path: &[&str]) -> String {
        self.real(at(&self.inputs, path)).to_json_string()
    }

    /// An answer with the temp root spelled `root_label` in its strings. Under a replaced root the separators are
    /// backslashes, as the goldens were recorded on Windows.
    pub fn portable(&self, value: &Json, root_label: &str) -> Json {
        map_strings(value, &|text| {
            let root = self.root_text();
            if !text.contains(&root) {
                return text.to_string();
            }
            let text = text.replace(&root, root_label);
            if cfg!(windows) { text } else { text.replace('/', "\\") }
        })
    }
}

pub(crate) fn at<'a>(value: &'a Json, path: &[&str]) -> &'a Json {
    path.iter().fold(value, |value, key| value.get(key).unwrap_or_else(|| panic!("no {key} of {path:?}")))
}

pub(crate) fn keys(value: &Json) -> Vec<String> {
    value.as_obj().expect("an object").keys().cloned().collect()
}

pub(crate) fn items(value: &Json) -> &Vec<Json> {
    value.as_arr().expect("an array")
}

pub(crate) fn text(value: &Json) -> &str {
    value.as_str().expect("a string")
}

pub(crate) fn object<const N: usize>(pairs: [(&str, Json); N]) -> Json {
    whmm_core::json::obj(pairs)
}

pub(crate) fn without(value: &Json, key: &str) -> Json {
    let mut out = value.clone();
    out.as_obj_mut().expect("an object").remove(key);
    out
}

pub(crate) fn map_strings(value: &Json, change: &dyn Fn(&str) -> String) -> Json {
    match value {
        Json::Str(text) => Json::Str(change(text)),
        Json::Arr(items) => Json::Arr(items.iter().map(|item| map_strings(item, change)).collect()),
        Json::Obj(fields) => {
            let mut out = JsonObject::new();
            for (key, item) in fields.iter() {
                out.insert(change(key), map_strings(item, change));
            }
            Json::Obj(out)
        }
        other => other.clone(),
    }
}

/// `whmm://icon/<generation>/` as `whmm://icon/0/`.
pub(crate) fn without_icon_generation(text: &str) -> String {
    const PREFIX: &str = "whmm://icon/";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(found) = rest.find(PREFIX) {
        out.push_str(&rest[..found + PREFIX.len()]);
        rest = &rest[found + PREFIX.len()..];
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && rest[digits..].starts_with('/') {
            out.push('0');
            rest = &rest[digits..];
        }
    }
    out.push_str(rest);
    out
}

fn first_difference(actual: &Json, expected: &Json) -> String {
    let value = |json: &Json| parse_json(&json.to_json_string()).unwrap();
    difference(&value(actual), &value(expected), false).unwrap_or_else(|| "key order differs".to_string())
}

/// Equal in content and in key and array order (`JSON.stringify` equality).
pub(crate) fn assert_same(actual: &Json, expected: &Json, label: &str) {
    if actual.to_json_string() != expected.to_json_string() {
        panic!("{label}: {}", first_difference(actual, expected));
    }
}

/// Equal in content; the key order of objects is not compared.
pub(crate) fn assert_equal(actual: &Json, expected: &Json, label: &str) {
    let value = |json: &Json| parse_json(&json.to_json_string()).unwrap();
    if let Some(found) = difference(&value(actual), &value(expected), false) {
        panic!("{label}: {found}");
    }
}

/// The repository's bundled schema folder.
pub(crate) fn schema_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../schema")
}
