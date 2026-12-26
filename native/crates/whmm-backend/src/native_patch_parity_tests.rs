// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays every frozen native patch fixture of `test/fixtures/nativePatchParity` (and the opt-in real corpus of
//! `test/fixtures/nativePatchCorpus`) through the `native_patches_*` commands, building the packs, requests and
//! observations like `test/helpers/nativePatchParity/{build,bytes,rustHarness,normalize}.ts`. The launch lifecycle
//! fixtures need `node` on PATH: it plays `WH3NativePatchHelper.exe`.
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use whmm_core::pack::{PackGame, PackReader};
use whmm_core::pack_write::{write_raw_pack, PackType, PackWriteEntry, PackWriteMetadata};
use whmm_core::sha256::sha256_hex;
use whmm_native_patches::hashing::{base64_decode_lenient, base64_encode};

use crate::parity_support::{difference, fixtures_root, frozen_cases, parse_json, read_json, replace_ignoring_case, utf16_units};
use crate::s24_test_support::TempRoot;
use crate::{Backend, NullSink};

const CASES: usize = 428;
/// Fixtures whose goldens hold win32-only path rules (`windowsOnly`).
const WINDOWS_ONLY: usize = 76;

fn root() -> PathBuf {
    fixtures_root().join("nativePatchParity")
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("not a string: {value}"))
}

/// Sets `key` only when `value` is there (`JSON.stringify` drops an `undefined` property).
fn put(map: &mut Map<String, Value>, key: &str, value: Option<&Value>) {
    if let Some(value) = value {
        map.insert(key.to_string(), value.clone());
    }
}

// --- temp folders and path labels -----------------------------------------------------------------------------------

struct Root {
    _temp: TempRoot,
    path: PathBuf,
    variants: Vec<String>,
}

impl Root {
    fn new() -> Self {
        let temp = TempRoot::new("np-parity");
        let created = text(temp.path());
        let real = text(&fs::canonicalize(temp.path()).unwrap());
        let real = real.strip_prefix(r"\\?\").unwrap_or(&real).to_string();
        let mut variants = vec![created];
        if variants[0] != real {
            variants.push(real.clone());
        }
        Self { _temp: temp, path: PathBuf::from(real), variants }
    }
}

/// `createPathNormalizer`: the temp root becomes `<TMP>/`.
fn tmp_text(value: &str, variants: &[String]) -> String {
    let mut needles: Vec<String> = variants.iter().flat_map(|variant| [variant.clone(), variant.replace('\\', "/")]).collect();
    needles.sort_by_key(|needle| std::cmp::Reverse(needle.len()));
    needles.iter().fold(value.to_string(), |text, needle| replace_ignoring_case(&text, needle, "<TMP>/", true))
}

fn map_strings(value: &Value, change: &dyn Fn(&str) -> String) -> Value {
    match value {
        Value::String(text) => Value::String(change(text)),
        Value::Array(list) => list.iter().map(|item| map_strings(item, change)).collect(),
        Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), map_strings(item, change))).collect()),
        other => other.clone(),
    }
}

/// `labelPaths`: each root (with its slash spellings) becomes its label, longest first.
fn label_text(value: &str, roots: &[(&[String], &str)]) -> String {
    let mut patterns: Vec<(String, String)> = roots
        .iter()
        .flat_map(|(variants, label)| {
            variants.iter().flat_map(move |root| {
                [root.clone(), root.replace('\\', "/"), root.replace('\\', "\\\\")].map(|needle| (needle, format!("{label}/")))
            })
        })
        .collect();
    patterns.sort_by_key(|(needle, _)| std::cmp::Reverse(needle.replace('\\', "\\\\").len()));
    let mut out = patterns.iter().fold(value.to_string(), |text, (needle, label)| replace_ignoring_case(&text, needle, label, true));
    for label in ["<TMP>/", "<PLAN>/"] {
        let mut parts = out.split(label);
        let mut joined = parts.next().unwrap_or_default().to_string();
        for part in parts {
            joined.push_str(label);
            joined.push_str(part.trim_start_matches(['\\', '/']));
        }
        out = joined;
    }
    out
}

fn labelled(value: &Value, roots: &[(&[String], &str)]) -> Value {
    map_strings(value, &|text| label_text(text, roots))
}

// --- engine text ----------------------------------------------------------------------------------------------------

/// `STRUCTURAL_DECODE_MESSAGES`: decoder messages that are compared as they are.
const STRUCTURAL: &[&str] = &[
    r"^declared size \d+ exceeds \d+$",
    r"^decoded size \d+ disagrees with declared size \d+$",
    r"^Zstandard frame omits its content size; refusing an unbounded decode$",
    r"^truncated Zstandard frame header$",
    r"^truncated Zstandard frame content-size field$",
    r"^Zstandard frame content size exceeds the safe integer range$",
    r"^truncated LZ4 frame header$",
    r"^unsupported or invalid LZ4 frame descriptor$",
    r"^invalid LZ4 maximum block size$",
    r"^truncated LZ4 content size$",
    r"^LZ4 content size exceeds the decoded output limit$",
    r"^truncated LZ4 dictionary ID$",
    r"^LZ4 dictionary frames are not supported$",
    r"^truncated LZ4 header checksum$",
    r"^LZ4 header checksum mismatch$",
    r"^LZ4 frame exceeds the \d+-byte output limit$",
    r"^truncated LZ4 block header$",
    r"^invalid or truncated LZ4 block$",
    r"^truncated LZ4 block checksum$",
    r"^LZ4 block checksum mismatch$",
    r"^truncated LZ4 content checksum$",
    r"^LZ4 content checksum mismatch$",
    r"^LZ4 decoded \d+ bytes, expected \d+$",
    r"^truncated LZ4 literal length$",
    r"^LZ4 literals exceed the encoded input or output limit$",
    r"^truncated LZ4 match offset$",
    r"^invalid LZ4 match offset$",
    r"^truncated LZ4 match length$",
    r"^LZ4 match exceeds the decoded output limit$",
    r"^LZ4 block has trailing bytes$",
    r"^decoded size exceeds \d+$",
];

/// `normalizeEngineText`: Node fs errors become `CODE path`, and the decoder's library texts `<engine-text>`.
struct EngineText {
    structural: Vec<regress::Regex>,
    os_error: regress::Regex,
    decode_failure: regress::Regex,
}

impl EngineText {
    fn new() -> Self {
        let regex = |pattern: &str| regress::Regex::new(pattern).unwrap();
        Self {
            structural: STRUCTURAL.iter().map(|pattern| regex(pattern)).collect(),
            os_error: regex(r"\b(E[A-Z0-9]{3,}): [^,\n']*, [a-z]+(?: '([^']*)')?(?: -> '([^']*)')?"),
            decode_failure: regex(r"(failed to decode packed payload .*? within \d+ bytes: )([\s\S]*)$"),
        }
    }

    fn normalize(&self, message: &str) -> String {
        let mut out = String::new();
        let mut at = 0;
        for found in self.os_error.find_iter(message) {
            out.push_str(&message[at..found.start()]);
            at = found.end();
            out.push_str(&message[found.group(1).unwrap()]);
            if let Some(first) = found.group(2) {
                out.push(' ');
                out.push_str(&message[first]);
            }
            if let Some(second) = found.group(3) {
                out.push_str(" -> ");
                out.push_str(&message[second]);
            }
        }
        out.push_str(&message[at..]);
        let Some(found) = self.decode_failure.find(&out) else { return out };
        let tail = out[found.group(2).unwrap()].replacen("content size; refusing", "content size;\0refusing", 1);
        let segments: Vec<String> = if tail.is_empty() {
            Vec::new()
        } else {
            tail.split("; ")
                .map(|segment| {
                    let restored = segment.replacen('\0', " ", 1);
                    if self.structural.iter().any(|pattern| pattern.find(&restored).is_some()) {
                        restored
                    } else {
                        "<engine-text>".to_string()
                    }
                })
                .collect()
        };
        format!("{}{}{}", &out[..found.start()], &out[found.group(1).unwrap()], segments.join("; "))
    }

    /// `relaxPlanner` / `relaxDecode` (only the error message) and `relaxHelper` (every string of the result).
    fn relax(&self, kind: &str, observation: &Value) -> Value {
        let mut out = observation.clone();
        out.as_object_mut().unwrap().remove("engine");
        if kind == "planner" || kind == "decoder" {
            if let Some(message) = out.pointer_mut("/error/message") {
                *message = json!(self.normalize(string(message)));
            }
        } else if let Some(result) = out.get_mut("result") {
            *result = map_strings(result, &|text| self.normalize(text));
        }
        out
    }
}

// --- packs (`build.ts`, `bytes.ts`) ---------------------------------------------------------------------------------

fn resolve_bytes(spec: &Value, counter: Option<&str>) -> Vec<u8> {
    let substitute = |text: &str| counter.map_or_else(|| text.to_string(), |counter| text.replace("{i}", counter));
    if let Some(value) = spec["text"].as_str() {
        return substitute(value).into_bytes();
    }
    if let Some(value) = spec["base64"].as_str() {
        return base64_decode_lenient(value);
    }
    let padded = &spec["padded"];
    let mut bytes = substitute(string(&padded["text"])).into_bytes();
    let length = padded["length"].as_u64().unwrap() as usize;
    assert!(bytes.len() <= length, "padded text is longer than its length");
    bytes.resize(length, string(&padded["fill"]).as_bytes()[0]);
    bytes
}

struct Expanded {
    name: String,
    bytes: Vec<u8>,
    compressed: bool,
    alias_of: Option<usize>,
    index: Value,
}

fn expand_entries(entries: &Value) -> Vec<Expanded> {
    let mut result: Vec<Expanded> = Vec::new();
    let mut first_expanded = Vec::new();
    for entry in array(entries) {
        first_expanded.push(result.len());
        let compressed = entry["compressed"].as_bool().unwrap_or(false);
        let name = string(&entry["name"]);
        let index = entry["index"].clone();
        if let Some(count) = entry["repeat"]["count"].as_u64() {
            let has_counter = entry["data"]["text"].as_str().is_some_and(|text| text.contains("{i}"));
            let first = result.len();
            for i in 0..count {
                let counter = format!("{i:04}");
                result.push(Expanded {
                    name: name.replace("{i}", &counter),
                    bytes: resolve_bytes(&entry["data"], Some(&counter)),
                    compressed,
                    alias_of: (!has_counter && i > 0).then_some(first),
                    index: index.clone(),
                });
            }
        } else {
            result.push(Expanded {
                name: name.to_string(),
                bytes: resolve_bytes(&entry["data"], None),
                compressed,
                alias_of: entry["alias"].as_u64().map(|alias| first_expanded[alias as usize]),
                index,
            });
        }
    }
    result
}

/// The bytes and the hand-made index of a header-less pack.
fn hand_layout(entries: &Value) -> (Vec<u8>, Value) {
    let expanded = expand_entries(entries);
    let mut regions: Vec<(usize, usize)> = Vec::new();
    let mut file = Vec::new();
    for entry in &expanded {
        match entry.alias_of {
            Some(alias) => regions.push(regions[alias]),
            None => {
                regions.push((file.len(), entry.bytes.len()));
                file.extend_from_slice(&entry.bytes);
            }
        }
    }
    let index = expanded
        .iter()
        .zip(&regions)
        .map(|(entry, (start, size))| {
            json!({
                "name": entry.name,
                "file_size": entry.index.get("file_size").cloned().unwrap_or_else(|| json!(size)),
                "start_pos": entry.index.get("start_pos").cloned().unwrap_or_else(|| json!(start)),
                "is_compressed": entry.compressed,
            })
        })
        .collect();
    (file, index)
}

struct Built {
    path: PathBuf,
    hand_index: Option<Value>,
}

fn build_packs(packs: &[Value], folder: &Path) -> HashMap<String, Built> {
    let mut built: HashMap<String, Built> = HashMap::new();
    for spec in packs {
        let path = folder.join(string(&spec["fileName"]));
        let mut item = Built { path: path.clone(), hand_index: None };
        if spec.get("sameFileAs").is_none() && spec["missing"] != true {
            if let Some(raw) = spec.get("rawFile") {
                fs::write(&path, resolve_bytes(raw, None)).unwrap();
            } else if spec["format"] == "hand" {
                let (file, index) = hand_layout(&spec["entries"]);
                fs::write(&path, file).unwrap();
                item.hand_index = Some(index);
            } else {
                let entries: Vec<PackWriteEntry> = expand_entries(&spec["entries"])
                    .into_iter()
                    .map(|entry| PackWriteEntry::buffer(entry.name, entry.bytes, entry.compressed))
                    .collect();
                let metadata = PackWriteMetadata {
                    game: PackGame::from_id("wh3").unwrap(),
                    byte_mask: 3,
                    ref_file_count: 0,
                    header_buffer: [0; 4],
                    dependencies: Vec::new(),
                    dependency_bytes: None,
                    trailing_bytes: None,
                    pack_type: Some(PackType::Mod),
                };
                write_raw_pack(&text(&path), &entries, &metadata).unwrap_or_else(|error| panic!("{}: {}", path.display(), error.0));
                if let Some(cut) = spec["truncateBy"].as_u64() {
                    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
                    let length = file.metadata().unwrap().len();
                    file.set_len(length - cut).unwrap();
                }
            }
        }
        built.insert(string(&spec["id"]).to_string(), item);
    }
    for spec in packs {
        if let Some(same) = spec["sameFileAs"].as_str() {
            let index = built[same].hand_index.clone();
            built.get_mut(string(&spec["id"])).unwrap().hand_index = index;
        }
    }
    built
}

/// `runId`, `targetPath`, `packs`, `effective` and `runtimeContributions` of the planner for a planner description.
fn planner_args(input: &Value, folder: &Path) -> Value {
    let packs = array(&input["packs"]);
    let built = build_packs(packs, folder);
    let target = folder.join("Warhammer3.exe");
    if let Some(bytes) = input.get("target") {
        fs::write(&target, resolve_bytes(bytes, None)).unwrap();
    }
    let spec = |id: &str| packs.iter().find(|pack| pack["id"] == id).unwrap_or_else(|| panic!("missing pack {id}"));
    let pack_value = |id: &str, priority: &Value| {
        let pack = &built[id];
        let mut value = json!({ "path": text(&pack.path), "priority": priority });
        let map = value.as_object_mut().unwrap();
        put(map, "displayName", spec(id).get("displayName"));
        put(map, "entries", pack.hand_index.as_ref());
        value
    };
    let mut enabled: Vec<Value> = array(&input["enabled"])
        .iter()
        .map(|id| {
            let mut value = pack_value(string(id), &spec(string(id))["priority"]);
            value["sourcePaths"] = json!([]);
            value
        })
        .collect();
    let base_name = |path: &str| Path::new(path).file_name().unwrap().to_string_lossy().to_lowercase();
    let contributions: Vec<Value> = array(&input["runtimeContributions"])
        .iter()
        .map(|contribution| {
            let source = match contribution["sourcePack"]["ref"].as_str() {
                Some(id) => text(&built[id].path),
                None => string(&contribution["sourcePack"]["path"]).to_string(),
            };
            let owner = enabled.iter_mut().find(|pack| base_name(string(&pack["path"])) == base_name(&source));
            if let Some(owner) = owner.filter(|owner| owner["path"] != source.as_str()) {
                owner["sourcePaths"].as_array_mut().unwrap().push(json!(source));
            }
            json!({
                "sourcePackPath": source,
                "sourceModName": contribution["sourceModName"],
                "fileName": contribution["fileName"],
                "bytesBase64": base64_encode(&resolve_bytes(&contribution["data"], None)),
            })
        })
        .collect();
    let effective: Vec<Value> = match input.get("effective") {
        Some(list) => array(list).iter().map(|item| pack_value(string(&item["pack"]), &item["priority"])).collect(),
        None => array(&input["enabled"]).iter().map(|id| pack_value(string(id), &spec(string(id))["priority"])).collect(),
    };
    json!({
        "runId": input["runId"],
        "targetPath": text(&target),
        "packs": enabled,
        "effective": effective,
        "runtimeContributions": contributions,
    })
}

// --- the commands ---------------------------------------------------------------------------------------------------

async fn call(backend: &Backend, command: &str, args: Value) -> Result<Value, String> {
    let response = backend.call(command, &args.to_string(), None).await.map_err(|error| format!("{command}: {}", error.message))?;
    let response: Value = serde_json::from_str(&response).unwrap();
    assert_eq!(response["engine"], "rust", "{command} did not report engine: rust");
    Ok(response)
}

async fn protocol(backend: &Backend, args: Value) -> Result<Value, String> {
    let response = call(backend, "native_patches_protocol_run", args).await?;
    Ok(parse_json(string(&response["resultJson"])).unwrap())
}

async fn run_decoder(backend: &Backend, input: &Value) -> Result<Value, String> {
    let folder = Root::new();
    let pack = folder.path.join("decode.pack");
    if input["missingFile"] != true {
        fs::write(&pack, resolve_bytes(&input["file"], None)).unwrap();
    }
    let mut args = json!({ "packPath": text(&pack), "entry": input["entry"] });
    let map = args.as_object_mut().unwrap();
    put(map, "maxDecodedBytes", input.get("maxDecodedBytes"));
    put(map, "expectedDecodedBytes", input.get("expectedDecodedBytes"));
    if input["shortRead"] == true {
        map.insert("simulateShortReadBy".into(), json!(1));
    }
    let result = call(backend, "native_patches_decode_entry", args).await?;
    Ok(if result["ok"] == true {
        json!({ "engine": "rust", "outcome": "ok", "ok": { "length": result["length"], "sha256": result["sha256"] } })
    } else {
        let message = tmp_text(result["error"].as_str().unwrap_or(""), &folder.variants);
        json!({ "engine": "rust", "outcome": "error", "error": { "class": "Error", "message": message } })
    })
}

async fn run_planner(backend: &Backend, input: &Value) -> Result<Value, String> {
    let folder = Root::new();
    let result = call(backend, "native_patches_inspect_plan", planner_args(input, &folder.path)).await?;
    let truthy = |key: &str| result.get(key).filter(|value| !value.is_null());
    let mut observation = Map::new();
    observation.insert("engine".into(), json!("rust"));
    let outcome = if truthy("error").is_some() { "error" } else if truthy("plan").is_some() { "plan" } else { "undefined" };
    observation.insert("outcome".into(), json!(outcome));
    if let Some(plan) = truthy("plan") {
        let many = array(&plan["packages"]).len() > 16;
        let packages: Vec<Value> = array(&plan["packages"])
            .iter()
            .map(|item| {
                let mut out = Map::new();
                for key in ["manifestPath", "sourcePackPath", "sourceModName", "sourcePackPaths", "contentHash"] {
                    put(&mut out, key, item.get(key));
                }
                if !many {
                    out.insert("manifest".into(), serde_json::from_str(string(&item["manifestJson"])).unwrap());
                }
                put(&mut out, "manifestJsonSha256", item.get("manifestJsonSha256"));
                let blocks: Vec<Value> = array(&item["blocks"])
                    .iter()
                    .map(|block| {
                        let mut out = Map::new();
                        for key in ["id", "size", "alignment", "protection", "bytes"] {
                            put(&mut out, key, block.get(key));
                        }
                        Value::Object(out)
                    })
                    .collect();
                out.insert("blocks".into(), Value::from(blocks));
                Value::Object(out)
            })
            .collect();
        let mut out = Map::new();
        put(&mut out, "protocol", plan.get("protocol"));
        let run_id = if plan["runId"] == input["runId"] { json!("<RUN>") } else { plan["runId"].clone() };
        out.insert("runId".into(), run_id);
        put(&mut out, "targetPath", plan.get("targetPath"));
        put(&mut out, "targetSha256", plan.get("targetSha256"));
        out.insert("packages".into(), Value::from(packages));
        observation.insert("plan".into(), Value::Object(out));
    }
    put(&mut observation, "skipped", result.get("notices"));
    if let Some(error) = truthy("error") {
        let value = if error["kind"] == "package" {
            let mut out = Map::new();
            out.insert("class".into(), json!("NativePatchPackageError"));
            for key in ["message", "packageIds", "packages"] {
                put(&mut out, key, error.get(key));
            }
            out.insert("stage".into(), json!("plan"));
            Value::Object(out)
        } else {
            json!({ "class": "Error", "message": error["message"], "stage": if error["kind"] == "pack" { "index" } else { "plan" } })
        };
        observation.insert("error".into(), value);
    }
    put(&mut observation, "packsRead", result.get("packsRead"));
    put(&mut observation, "effectiveContentCalls", truthy("effectiveContentCalls"));
    Ok(map_strings(&Value::Object(observation), &|text| tmp_text(text, &folder.variants)))
}

async fn run_templates(backend: &Backend, input: &Value) -> Result<Value, String> {
    let folder = Root::new();
    let built = build_packs(std::slice::from_ref(&input["pack"]), &folder.path);
    let pack = &built[string(&input["pack"]["id"])];
    let result = call(backend, "native_patches_list_flow_templates", json!({ "packPath": text(&pack.path), "game": "wh3" })).await?;
    let observation = json!({ "engine": "rust", "result": result["result"] });
    Ok(map_strings(&observation, &|text| tmp_text(text, &folder.variants)))
}

// --- the helper protocol --------------------------------------------------------------------------------------------

const FAKE_HELPER_SCRIPT: &str = r#"
const fs = require("node:fs");
const cfg = JSON.parse(process.argv[1]);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const write = (step) => {
  const body = { protocol: 1, runId: step.runId === "other" ? "other-run" : step.runId === "empty" ? "" : cfg.runId, state: step.state };
  for (const key of ["message", "failedPackageIds", "terminationConfirmed", "retryable"]) if (step[key] !== undefined) body[key] = step[key];
  fs.writeFileSync(cfg.paths.status + ".tmp", JSON.stringify(body));
  // As the real helper: Windows refuses to replace the file while the manager reads it.
  for (const deadline = Date.now() + 2000; ; ) {
    try {
      return fs.renameSync(cfg.paths.status + ".tmp", cfg.paths.status);
    } catch (error) {
      if (!["EPERM", "EACCES", "EBUSY"].includes(error.code) || Date.now() >= deadline) throw error;
    }
  }
};
if (cfg.ready) fs.writeFileSync(cfg.ready, "1");
(async () => {
  const safety = setTimeout(() => process.exit(9), 20000);
  for (const step of cfg.steps) {
    if (step.op === "status") write(step);
    else if (step.op === "waitFor") {
      const end = Date.now() + (step.maxMs ?? 8000);
      while (!fs.existsSync(cfg.paths[step.file]) && Date.now() < end) await sleep(5);
    } else if (step.op === "sleep") await sleep(step.ms);
    else if (step.op === "exit") process.exit(step.code);
    else if (step.op === "hang") await new Promise(() => {});
  }
  clearTimeout(safety);
  process.exit(0);
})();
"#;

/// `Object.keys(JSON.parse(text))` of an object.
fn top_level_keys(text: &str) -> Vec<String> {
    struct Keys(Vec<String>);
    impl<'de> serde::Deserialize<'de> for Keys {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Visitor;
            impl<'de> serde::de::Visitor<'de> for Visitor {
                type Value = Keys;
                fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                    formatter.write_str("an object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                    let mut keys = Vec::new();
                    while let Some(key) = map.next_key::<String>()? {
                        map.next_value::<serde::de::IgnoredAny>()?;
                        keys.push(key);
                    }
                    Ok(Keys(keys))
                }
            }
            deserializer.deserialize_map(Visitor)
        }
    }
    serde_json::from_str::<Keys>(text).unwrap().0
}

/// `statSync(target).mode & 0o777` as Node reports it, in octal.
fn mode(target: &Path) -> Option<String> {
    let metadata = fs::metadata(target).ok()?;
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&metadata.permissions()) & 0o777;
    #[cfg(not(unix))]
    let mode = if metadata.permissions().readonly() { 0o444 } else { 0o666 };
    Some(format!("{mode:o}"))
}

/// Every file of a run folder: size, and the text of the small protocol files.
fn run_folder_files(directory: &Path) -> Map<String, Value> {
    crate::parity_support::files_below(directory)
        .into_iter()
        .map(|relative| {
            let full = directory.join(&relative);
            let mut value = json!({ "size": fs::metadata(&full).unwrap().len() });
            if ["status.json", "release.signal", "cancel.signal", "decision.json"].contains(&relative.as_str()) {
                value["text"] = json!(String::from_utf8_lossy(&fs::read(&full).unwrap()));
            }
            (relative, value)
        })
        .collect()
}

async fn run_ensure(backend: &Backend, input: &Value, root: &Root) -> Result<Value, String> {
    let app_data = root.path.join("app");
    let source = root.path.join("source").join("WH3NativePatchHelper.exe");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    match string(&input["source"]) {
        "present" => fs::write(&source, "helper bytes v2").unwrap(),
        "directory" => fs::create_dir(&source).unwrap(),
        _ => {}
    }
    let target_directory = app_data.join("nativePatchHelper");
    let target = target_directory.join("WH3NativePatchHelper.exe");
    // 2001-02-03T04:05:06Z
    let old_time = UNIX_EPOCH + Duration::from_secs(981_173_106);
    let existing = string(&input["existing"]);
    if existing != "none" {
        fs::create_dir_all(&target_directory).unwrap();
        if existing == "directory" {
            fs::create_dir(&target).unwrap();
        } else {
            fs::write(&target, if existing == "identical" { "helper bytes v2" } else { "older helper bytes" }).unwrap();
            fs::OpenOptions::new().write(true).open(&target).unwrap().set_modified(old_time).unwrap();
        }
    }
    let args = json!({ "step": "ensureHelper", "appDataPath": text(&app_data), "helperResourcePath": text(&source) });
    let response = protocol(backend, args).await?;
    let names = |value: &Value| labelled(value, &[(&root.variants, "<TMP>")]);
    let mut result = Map::new();
    if let Some(error) = response.get("error").filter(|error| !error.is_null()) {
        result.insert("error".into(), names(&json!({ "class": "Error", "message": error["message"] })));
    } else {
        let metadata = fs::metadata(&target).ok();
        let is_file = metadata.as_ref().is_some_and(|metadata| metadata.is_file());
        result.insert("helperPath".into(), names(&response["helperPath"]));
        if is_file {
            result.insert("copySha256".into(), json!(sha256_hex(&fs::read(&target).unwrap())));
        }
        if existing != "none" {
            let unchanged = is_file && metadata.unwrap().modified().unwrap() == old_time;
            result.insert("mtimeUnchanged".into(), json!(unchanged));
        }
    }
    if input["source"] == "present" {
        result.insert("expectedSourceSha256".into(), json!(sha256_hex(b"helper bytes v2")));
    }
    Ok(Value::Object(result))
}

async fn run_invocation(backend: &Backend, input: &Value, root: &Root) -> Result<Value, String> {
    let app_data = root.path.join("app");
    let source = root.path.join("source").join("WH3NativePatchHelper.exe");
    if input["helperSource"] == "present" {
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "fake helper bytes").unwrap();
    }
    let finder: Vec<Value> = input["finder"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(command, found)| json!({ "command": command, "path": found }))
        .collect();
    let mut args = json!({
        "step": "resolveInvocation",
        "appDataPath": text(&app_data),
        "helperResourcePath": text(&source),
        "runDirectory": text(&app_data.join("nativePatchRuns").join("run-x")),
        "platform": input["platform"],
        "steamId": input["steamId"],
        "testFinder": finder,
    });
    put(args.as_object_mut().unwrap(), "testFlatpakProbe", input.get("flatpakProbe"));
    let response = protocol(backend, args).await?;
    let probe_calls: Vec<Value> = array(&response["probeCalls"])
        .iter()
        .map(|item| json!({ "file": item["file"], "args": item["args"], "options": { "stdio": "ignore", "timeout": 3000 } }))
        .collect();
    let mut result = Map::new();
    put(&mut result, "result", response.get("result"));
    put(&mut result, "finderCalls", response.get("finderCalls"));
    result.insert("probeCalls".into(), Value::from(probe_calls));
    Ok(labelled(&Value::Object(result), &[(&root.variants, "<TMP>")]))
}

/// The messages the planner's `messages` step writes; the notice texts are composed as the harness always did.
async fn run_messages(backend: &Backend, input: &Value) -> Result<Value, String> {
    let user = array(&input["userMessages"]);
    let notices = array(&input["skipNotices"]);
    let mut cases = user.to_vec();
    cases.extend(notices.iter().filter(|notice| notice["policy"] == "warn").map(|notice| json!({ "outcome": "skipped", "packages": [notice] })));
    let response = protocol(backend, json!({ "step": "messages", "messageCases": cases })).await?;
    let messages = array(&response["messages"]);
    let mut warnings = messages[user.len()..].iter();
    let skip: Vec<Value> = notices
        .iter()
        .map(|notice| {
            let warn = notice["policy"] == "warn";
            let source = notice["sourceModName"].as_str().or(notice["sourcePackPath"].as_str()).filter(|s| !s.is_empty());
            json!({
                "text": format!(
                    "Native patch '{}' from '{}' was skipped: {}",
                    string(&notice["packageId"]),
                    source.unwrap_or("unknown mod"),
                    string(&notice["message"])
                ),
                "userMessage": if warn { warnings.next().cloned().unwrap_or(Value::Null) } else { Value::Null },
                "channel": if warn { "reportGameLaunchError" } else { "console.log" },
            })
        })
        .collect();
    Ok(json!({ "userMessages": &messages[..user.len()], "skipNotices": skip }))
}

fn corrupt_block(input: &Value) -> Option<Value> {
    input.get("corruptBlock").map(|block| json!([block["package"], block["block"]]))
}

/// The planner description of a protocol fixture, built in its own folder (`<PLAN>`).
fn protocol_planner(input: &Value) -> (Root, String) {
    let folder = Root::new();
    let mut planner = input["planner"].clone();
    planner.as_object_mut().unwrap().remove("runtimeContributions");
    let args = planner_args(&planner, &folder.path).to_string();
    (folder, args)
}

async fn run_plan_files(backend: &Backend, input: &Value, root: &Root) -> Result<Value, String> {
    let (folder, planner) = protocol_planner(input);
    let app_data = root.path.join("app");
    let game = root.path.join("game");
    let run_folder = app_data.join("nativePatchRuns").join(string(&input["planner"]["runId"]));
    fs::create_dir_all(&app_data).unwrap();
    fs::create_dir_all(&game).unwrap();
    if input["preexistingRunFolder"] == true {
        fs::create_dir_all(&run_folder).unwrap();
    }
    if let Some(name) = input["preexistingPayload"].as_str() {
        let payload = run_folder.join("payloads").join(name);
        fs::create_dir_all(payload.parent().unwrap()).unwrap();
        fs::write(payload, "occupied fixture payload").unwrap();
    }
    let working = match string(&input["gameWorkingDirectory"]) {
        "<GAME>" => text(&game),
        other => other.to_string(),
    };
    let mut args = json!({
        "step": "writeFiles",
        "appDataPath": text(&app_data),
        "platform": input["platform"],
        "gameArgumentUnits": array(&input["gameArguments"]).iter().map(|value| utf16_units(string(value))).collect::<Vec<_>>(),
        "gameWorkingDirectory": working,
        "testPlannerArgsJson": planner,
    });
    put(args.as_object_mut().unwrap(), "testCorruptBlock", corrupt_block(input).as_ref());
    let response = protocol(backend, args).await?;

    let roots: [(&[String], &str); 2] = [(&folder.variants, "<PLAN>"), (&root.variants, "<TMP>")];
    let mut output = Map::new();
    if let Some(error) = response.get("error").filter(|error| !error.is_null()) {
        output.insert("error".into(), labelled(&json!({ "class": "Error", "message": error["message"] }), &roots));
    }
    if let Some(files) = response.get("files").filter(|files| !files.is_null()) {
        output.insert("files".into(), labelled(files, &roots));
    }
    output.insert("runFolderExists".into(), json!(run_folder.exists()));
    if run_folder.exists() {
        let view: Map<String, Value> = run_folder_files(&run_folder)
            .into_iter()
            .map(|(name, file)| {
                let mut out = Map::new();
                if name != "plan.json" {
                    out.insert("size".into(), file["size"].clone());
                }
                if name.ends_with(".bin") {
                    out.insert("sha256".into(), json!(sha256_hex(&fs::read(run_folder.join(&name)).unwrap())));
                }
                (name, Value::Object(out))
            })
            .collect();
        output.insert("folder".into(), Value::Object(view));
    }
    let mut modes = Map::new();
    let plan_path = run_folder.join("plan.json");
    for (key, target) in [("runDirectory", run_folder.clone()), ("payloads", run_folder.join("payloads")), ("plan", plan_path.clone())] {
        put(&mut modes, key, mode(&target).map(Value::from).as_ref());
    }
    output.insert("modes".into(), Value::Object(modes));
    if let Ok(plan) = fs::read_to_string(&plan_path) {
        let normalized = label_text(&plan, &roots);
        output.insert("planJsonText".into(), json!(normalized));
        output.insert("planJsonSha256".into(), json!(sha256_hex(normalized.as_bytes())));
        output.insert("planJsonBytes".into(), json!(normalized.len()));
        let keys = top_level_keys(&plan);
        output.insert("planKeyOrder".into(), json!(keys));
        output.insert("plan".into(), labelled(&parse_json(&plan).unwrap(), &roots));
    }
    Ok(labelled(&Value::Object(output), &[(&root.variants, "<TMP>")]))
}

async fn run_lifecycle(backend: &Backend, input: &Value, root: &Root) -> Result<Value, String> {
    let (folder, planner) = protocol_planner(input);
    let app_data = root.path.join("app");
    let game = root.path.join("game");
    let source = root.path.join("source").join("WH3NativePatchHelper.exe");
    fs::create_dir_all(&app_data).unwrap();
    fs::create_dir_all(&game).unwrap();
    if input["helperMissing"] != true {
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&source, "fake helper bytes").unwrap();
    }
    let ready = root.path.join("ready");
    fs::create_dir_all(&ready).unwrap();
    let plan_driver = input["driver"] == "plan";
    let mut args = json!({
        "step": if plan_driver { "launchPlan" } else { "launchHelper" },
        "testPlannerArgsJson": planner,
        "appDataPath": text(&app_data),
        "platform": if plan_driver { input["platform"].clone() } else { json!("win32") },
        "steamId": "1142710",
        "gameArgumentUnits": if plan_driver { vec![utf16_units("launch.txt")] } else { Vec::new() },
        "gameWorkingDirectory": text(&game),
        "helperResourcePath": text(&source),
        "testLauncher": input["launcher"].as_str().unwrap_or("windows"),
        "testHelperProgram": "node",
        "testHelperArgs": ["-e", FAKE_HELPER_SCRIPT],
        "testAttempts": array(&input["attempts"]).iter().map(Value::to_string).collect::<Vec<_>>(),
        "testReadyDir": text(&ready),
        "testFinder": [{ "command": "protontricks-launch", "path": "/fake/bin/protontricks-launch" }],
        "testRunIds": (1..=64).map(|n| format!("attempt-{n:04}")).collect::<Vec<_>>(),
    });
    let map = args.as_object_mut().unwrap();
    put(map, "testCorruptBlock", corrupt_block(input).as_ref());
    put(map, "testTimeoutMs", input.get("timeoutMs"));
    put(map, "testSpawnThrows", input.get("spawnThrows"));
    put(map, "testTimeScale", input.get("timeScale"));
    let result = protocol(backend, args).await?;
    let mut run_folders = result["removed"].as_object().cloned().unwrap_or_default();
    if let Ok(entries) = fs::read_dir(app_data.join("nativePatchRuns")) {
        for entry in entries.map(Result::unwrap).filter(|entry| entry.path().is_dir()) {
            let name = entry.file_name().to_string_lossy().into_owned();
            run_folders.insert(name, json!({ "removed": false, "files": run_folder_files(&entry.path()) }));
        }
    }
    let or = |key: &str, fallback: Value| result.get(key).filter(|value| !value.is_null()).cloned().unwrap_or(fallback);
    let output = json!({
        "result": result["result"],
        "spawns": or("spawns", json!([])),
        "attemptCallbacks": or("attemptCallbacks", json!(0)),
        "skipped": or("skipped", json!([])),
        "runFolders": run_folders,
    });
    Ok(labelled(&output, &[(&folder.variants, "<PLAN>"), (&root.variants, "<TMP>")]))
}

/// `runFrozenNativePatchFixture`.
async fn run_fixture(backend: &Backend, input: &Value) -> Result<Value, String> {
    let kind = string(&input["kind"]);
    let root = match kind {
        "decoder" => return run_decoder(backend, input).await,
        "planner" => return run_planner(backend, input).await,
        "templates-ipc" => return run_templates(backend, input).await,
        _ => Root::new(),
    };
    let result = match kind {
        "helper-ensure" => run_ensure(backend, input, &root).await?,
        "helper-invocation" => run_invocation(backend, input, &root).await?,
        "helper-messages" => run_messages(backend, input).await?,
        "helper-plan-files" => run_plan_files(backend, input, &root).await?,
        "helper-lifecycle" => run_lifecycle(backend, input, &root).await?,
        other => return Err(format!("unknown fixture kind {other}")),
    };
    Ok(json!({ "engine": "rust", "result": result }))
}

/// The size of a kept `plan.json` follows the length of the temp folder's path, which differs between machines (the
/// plan's content is pinned by the `helper-plan-files` fixtures, where the size is left out too).
fn without_plan_sizes(observation: &Value) -> Value {
    let mut out = observation.clone();
    for pointer in ["/result/runFolders", "/runFolders"] {
        if let Some(folders) = out.pointer_mut(pointer).and_then(Value::as_object_mut) {
            for plan in folders.values_mut().filter_map(|folder| folder.pointer_mut("/files/plan.json")) {
                plan.as_object_mut().unwrap().remove("size");
            }
        }
    }
    out
}

/// The comparison of the Vitest replay, with its accepted differences.
fn compare(engine_text: &EngineText, input: &Value, golden: &Value, actual: &Value) -> Option<String> {
    let kind = string(&input["kind"]);
    let ts = &golden["observation"];
    let accepted = golden["rustExpected"]["difference"].as_str().unwrap_or("");
    let same = |actual: &Value, expected: &Value| difference(actual, expected, false);
    let relaxed = |actual: &Value, expected: &Value| {
        same(&without_plan_sizes(&engine_text.relax(kind, actual)), &without_plan_sizes(&engine_text.relax(kind, expected)))
    };
    let failed = |ok: bool, what: &str| (!ok).then(|| format!("{what}: {actual}"));
    if actual["engine"] != "rust" {
        return Some("not the Rust engine".into());
    }
    match (kind, accepted) {
        ("planner", "D-NP-INDEX-ERROR") => failed(actual["outcome"] == "error", "outcome")
            .or_else(|| failed(actual["error"]["class"] == "Error" && actual["error"]["stage"] == "index", "error"))
            .or_else(|| failed(actual["error"].get("packageIds").is_none() && actual["error"].get("packages").is_none(), "error packages"))
            .or_else(|| ["skipped", "packsRead", "effectiveContentCalls"].into_iter().find_map(|key| same(&actual[key], &ts[key]))),
        ("helper-plan-files", _) if input.get("corruptBlock").is_some() => {
            same(&actual["result"], &json!({ "error": ts["result"]["error"], "modes": {}, "runFolderExists": false }))
        }
        ("helper-lifecycle", "D-NP-ORPHAN") => {
            let mut result = ts["result"].clone();
            result["runFolders"] = json!({});
            relaxed(actual, &json!({ "result": result }))
        }
        ("helper-lifecycle", "D-NP-CANCEL-RELEASED") => {
            let without_result = |value: &Value| {
                let mut value = value.clone();
                value.as_object_mut().unwrap().remove("result");
                without_plan_sizes(&value)
            };
            let outcome = &actual["result"]["result"];
            failed(outcome["started"] == true || matches!(outcome["kind"].as_str(), Some("started" | "unpatched")), "not started")
                .or_else(|| same(&without_result(&actual["result"]), &without_result(&ts["result"])))
        }
        ("helper-lifecycle", "D-NP-LINUX-EXIT") => {
            let outcome = &actual["result"]["result"];
            let message = outcome["message"].as_str().unwrap_or("");
            failed(outcome["cancellationAcknowledged"] == true, "cancellation")
                .or_else(|| failed(outcome["started"] == false || outcome["kind"] == "failed", "not failed"))
                .or_else(|| {
                    let exited = message.contains("exited before reporting any state") || message.contains("helper exited with code");
                    failed(exited, "message")
                })
                .or_else(|| same(&actual["result"]["spawns"], &ts["result"]["spawns"]))
        }
        _ => relaxed(actual, golden["rustExpected"].get("expect").unwrap_or(ts)),
    }
}

/// Replays the fixtures whose kind `wanted` accepts on `threads` threads; returns (replayed, skipped, failures).
fn replay(wanted: fn(&str) -> bool, threads: usize) -> (usize, usize, Vec<String>) {
    let cases: Vec<(String, Value)> = frozen_cases(&root(), CASES, &["input.json", "golden.json"])
        .into_iter()
        .map(|name| {
            let input = read_json(&root().join(&name).join("input.json"));
            (name, input)
        })
        .filter(|(_, input)| wanted(string(&input["kind"])))
        .collect();
    let next = AtomicUsize::new(0);
    let engine_text = EngineText::new();
    let backend = Backend::with_commands("0.0.0-parity", Arc::new(NullSink), crate::commands::all_commands());
    let results: Vec<(usize, usize, Vec<String>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
                    let (mut replayed, mut skipped, mut failures) = (0, 0, Vec::new());
                    while let Some((name, input)) = cases.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if !cfg!(windows) && input["windowsOnly"] == true {
                            skipped += 1;
                            continue;
                        }
                        let golden = read_json(&root().join(name).join("golden.json"));
                        let found = match runtime.block_on(run_fixture(&backend, input)) {
                            Ok(actual) => compare(&engine_text, input, &golden, &actual),
                            Err(error) => Some(error),
                        };
                        replayed += 1;
                        failures.extend(found.map(|found| format!("{name}: {found}")));
                    }
                    (replayed, skipped, failures)
                })
            })
            .collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).collect()
    });
    let mut total = (0, 0, Vec::new());
    for (replayed, skipped, failures) in results {
        total.0 += replayed;
        total.1 += skipped;
        total.2.extend(failures);
    }
    total.2.sort();
    total
}

fn assert_replay(wanted: fn(&str) -> bool, threads: usize, expected: usize) {
    let (replayed, skipped, failures) = replay(wanted, threads);
    assert_eq!(replayed + skipped, expected, "case count");
    assert!(failures.is_empty(), "{} of {replayed} fixtures differ:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn every_planner_decoder_and_template_fixture_matches_its_frozen_golden() {
    assert_replay(|kind| matches!(kind, "planner" | "decoder" | "templates-ipc"), 4, 367);
}

#[test]
fn every_helper_protocol_fixture_matches_its_frozen_golden() {
    assert_replay(|kind| kind.starts_with("helper-"), 4, 61);
}

#[test]
fn the_fixture_kinds_and_windows_only_count_are_the_frozen_ones() {
    let mut windows_only = 0;
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for name in frozen_cases(&root(), CASES, &["input.json", "golden.json"]) {
        let input = read_json(&root().join(name).join("input.json"));
        windows_only += usize::from(input["windowsOnly"] == true);
        *kinds.entry(string(&input["kind"]).to_string()).or_default() += 1;
    }
    let expected: HashMap<String, usize> = [
        ("planner", 225),
        ("decoder", 126),
        ("templates-ipc", 16),
        ("helper-lifecycle", 36),
        ("helper-invocation", 10),
        ("helper-plan-files", 8),
        ("helper-ensure", 6),
        ("helper-messages", 1),
    ]
    .into_iter()
    .map(|(kind, count)| (kind.to_string(), count))
    .collect();
    assert_eq!(kinds, expected);
    assert_eq!(windows_only, WINDOWS_ONLY);
}

// --- the real corpus (`test/fixtures/nativePatchCorpus`) ------------------------------------------------------------

fn corpus_root() -> PathBuf {
    fixtures_root().join("nativePatchCorpus")
}

const GAME_DATA_FOLDER: &str = r"K:\SteamLibrary\steamapps\common\Total War WARHAMMER III\data";

#[test]
fn the_native_patch_corpus_golden_matches_its_manifest() {
    let manifest = read_json(&corpus_root().join("manifest.json"));
    let golden = fs::read(corpus_root().join("golden.json")).unwrap();
    assert_eq!(manifest["files"]["golden.json"], json!(sha256_hex(&golden)));
}

/// Files, bytes and a hash of the (path, size, mtime) lines below `folder`.
fn list_tree(folder: &Path) -> (usize, u64, String) {
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current).into_iter().flatten().filter_map(Result::ok) {
            let path = entry.path();
            let Ok(metadata) = entry.metadata() else { continue };
            if metadata.is_dir() {
                pending.push(path);
            } else {
                bytes += metadata.len();
                lines.push(format!("{}\t{}\t{:?}", text(&path).to_lowercase(), metadata.len(), metadata.modified().ok()));
            }
        }
    }
    lines.sort();
    (lines.len(), bytes, sha256_hex(lines.join("\n").as_bytes()))
}

/// Which codec the stored bytes of a compressed entry use.
fn detect_codec(stored: &[u8]) -> String {
    let near = |magic: [u8; 4]| stored.windows(4).take(33).any(|window| window == magic);
    if near([0x28, 0xb5, 0x2f, 0xfd]) {
        return "zstd".into();
    }
    if near([0x04, 0x22, 0x4d, 0x18]) {
        return "lz4-frame".into();
    }
    for offset in [4usize, 0, 8, 12, 16].into_iter().filter(|offset| *offset < stored.len()) {
        let inflates = |mut decoder: Box<dyn std::io::Read + '_>| std::io::copy(&mut decoder, &mut std::io::sink()).is_ok();
        if inflates(Box::new(flate2::read::DeflateDecoder::new(&stored[offset..]))) {
            return format!("inflate-raw@{offset}");
        }
        if inflates(Box::new(flate2::read::ZlibDecoder::new(&stored[offset..]))) {
            return format!("inflate-zlib@{offset}");
        }
    }
    "unknown".into()
}

async fn plan_summary(backend: &Backend, pack: &Path) -> Value {
    let temp = Root::new();
    let target = temp.path.join("Warhammer3.exe");
    fs::write(&target, "fake target exe for the corpus run").unwrap();
    let name = pack.file_name().unwrap().to_string_lossy().into_owned();
    let packs = json!([{ "path": text(pack), "priority": 0, "displayName": name }]);
    let args = json!({ "runId": "corpus-run", "targetPath": text(&target), "packs": packs, "effective": packs, "runtimeContributions": [] });
    let result = call(backend, "native_patches_inspect_plan", args).await.unwrap();
    let skipped: Vec<Value> = array(&result["notices"])
        .iter()
        .map(|notice| json!({ "packageId": notice["packageId"], "policy": notice["policy"], "message": notice["message"] }))
        .collect();
    if !result["error"].is_null() {
        let message = string(&result["error"]["message"]).replace(&text(&temp.path), "<TMP>");
        return json!({ "outcome": "error", "error": message, "skipped": skipped });
    }
    if result["plan"].is_null() {
        return json!({ "outcome": "undefined", "skipped": skipped });
    }
    let packages: Vec<Value> = array(&result["plan"]["packages"])
        .iter()
        .map(|item| {
            let manifest: Value = serde_json::from_str(string(&item["manifestJson"])).unwrap();
            let blocks: Vec<Value> = array(&item["blocks"])
                .iter()
                .map(|block| json!({ "id": block["id"], "size": block["size"], "sha256": block["bytes"]["sha256"] }))
                .collect();
            let mut out = json!({
                "id": manifest["package"]["id"],
                "version": manifest["package"]["version"],
                "formatVersion": manifest["format_version"],
                "manifestPath": item["manifestPath"],
                "sourcePackFile": Path::new(string(&item["sourcePackPath"])).file_name().unwrap().to_string_lossy(),
                "contentHash": item["contentHash"],
                "manifestJsonSha256": item["manifestJsonSha256"],
                "blocks": blocks,
            });
            let map = out.as_object_mut().unwrap();
            put(map, "onFailure", manifest.get("on_failure"));
            put(map, "sourceModName", item.get("sourceModName"));
            out
        })
        .collect();
    json!({ "outcome": "plan", "packages": packages, "skipped": skipped })
}

#[tokio::test]
#[ignore = "reads the game data folder; set WHMM_NATIVE_PATCH_CORPUS=1"]
async fn the_native_patch_corpus_matches_its_frozen_golden() {
    if std::env::var("WHMM_NATIVE_PATCH_CORPUS").as_deref() != Ok("1") {
        eprintln!("set WHMM_NATIVE_PATCH_CORPUS=1");
        return;
    }
    let golden = read_json(&corpus_root().join("golden.json"));
    let data = Path::new(GAME_DATA_FOLDER);
    for input in array(&golden["inputs"]) {
        // The recorded mtime is an ISO text; size and content identify the input.
        let bytes = fs::read(data.join(string(&input["name"]))).ok();
        if bytes.is_none_or(|bytes| input["size"].as_u64() != Some(bytes.len() as u64) || input["sha256"] != json!(sha256_hex(&bytes))) {
            eprintln!("skipped: corpus input {} is missing or changed", input["name"]);
            return;
        }
    }
    let app_folder = std::env::var_os("APPDATA").map(|folder| PathBuf::from(folder).join("wh3mm")).unwrap_or_default();
    let before = (list_tree(data), list_tree(&app_folder));
    let backend = Backend::with_commands("0.0.0-parity", Arc::new(NullSink), crate::commands::all_commands());
    let wizard = data.join("pj_wizard_regiments.pack");
    let flow = data.join("target_test_flow.pack");

    let reader = PackReader::open(&text(&wizard), PackGame::from_id("wh3").unwrap(), u64::MAX).unwrap();
    let mut manifests = Vec::new();
    for (index, entry) in reader.index().entries.iter().enumerate() {
        let lower = entry.name.to_ascii_lowercase();
        if !lower.starts_with("whmm_patches\\") && !lower.starts_with("whmm_patches/") {
            continue;
        }
        let entry_args = json!({ "name": entry.name, "file_size": entry.file_size, "start_pos": entry.start_pos, "is_compressed": entry.is_compressed });
        let args = json!({ "packPath": text(&wizard), "entry": entry_args, "maxDecodedBytes": 8 * 1024 * 1024 });
        let decoded = call(&backend, "native_patches_decode_entry", args).await.unwrap();
        assert_eq!(decoded["ok"], true, "{decoded}");
        let codec = if entry.is_compressed { detect_codec(&reader.read_raw(index).unwrap()) } else { "none".into() };
        manifests.push(json!({
            "name": entry.name,
            "compressed": entry.is_compressed,
            "storedSize": entry.file_size,
            "codec": codec,
            "decodedSize": decoded["length"],
            "decodedSha256": decoded["sha256"],
        }));
    }
    let templates = call(&backend, "native_patches_list_flow_templates", json!({ "packPath": text(&flow), "game": "wh3" })).await.unwrap();
    let results = json!({
        "wizard": { "manifests": manifests, "plan": plan_summary(&backend, &wizard).await },
        "flow": { "templates": templates["result"], "plan": plan_summary(&backend, &flow).await },
        "mapping": { "plan": plan_summary(&backend, &data.join("target_unit_sets_mapping.pack")).await },
    });
    assert_eq!((list_tree(data), list_tree(&app_folder)), before, "a real folder changed");
    assert_eq!(difference(&results, &golden["results"], false), None);
}
