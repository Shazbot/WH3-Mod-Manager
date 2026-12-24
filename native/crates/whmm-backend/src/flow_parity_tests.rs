// Frozen fixtures: the Vitest writers of the recorded TypeScript answers under `test/` were removed with Electron
// (tag `last-electron`). Do not edit a golden to make a test pass.
//! Replays every frozen flow fixture of `test/fixtures/flowParity` (and the opt-in real corpus of
//! `test/fixtures/flowParityCorpus`) through `flows_execute_graph` / `flows_run_launch`, with the request and the
//! observation of `test/helpers/flowParity/{engine,env,normalize,fixtures}.ts`.
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use whmm_core::db::{parse_db_table, parse_loc_table, read_preamble, CellValue, DbVersion};
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackGame, PackReader};
use whmm_core::pack_write::{write_raw_pack, PackWriteEntry, PackWriteMetadata};
use whmm_core::sha256::sha256_hex;

use crate::parity_support::{difference, files_below, fixtures_root, frozen_cases, read_json, replace_ignoring_case};
use crate::s24_test_support::TempRoot;
use crate::{Backend, CommandError, EventSink};

const CASES: usize = 82;
/// Fixtures with a node type the engine does not have: the whole request is refused.
const REFUSED: &[&str] = &["exec-failures-and-graph-errors"];
pub(crate) const NOW_ISO: &str = "2026-12-04T10:05:33.000Z";
pub(crate) const RANDOM_SEED: u32 = 0x5eed;
const MAX_ROWS_PER_TABLE: usize = 200;
const MAX_TEXT_BYTES: u64 = 4096;

#[derive(Default)]
struct Recorder(Mutex<Vec<(String, String)>>);

impl EventSink for Recorder {
    fn emit(&self, name: &str, payload_json: String) {
        self.0.lock().unwrap().push((name.to_string(), payload_json));
    }
}

fn root() -> PathBuf {
    fixtures_root().join("flowParity")
}

fn cases() -> Vec<String> {
    frozen_cases(&root(), CASES, &["graph.json", "golden.json"])
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn names(value: &Value) -> Vec<String> {
    value.as_array().map(|list| list.iter().map(|item| item.as_str().unwrap().to_string()).collect()).unwrap_or_default()
}

/// The `onnxruntime-node` library of the checkout, or `WHMM_ONNXRUNTIME_PATH`.
pub(crate) fn onnx_runtime_path() -> Option<String> {
    if let Ok(path) = std::env::var("WHMM_ONNXRUNTIME_PATH") {
        return Some(path);
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    crate::app::launch_resources::staged_onnx_runtime(&text(&folder), false)
}

/// A constructed (order-free) part of a request.
fn ordered(value: Value) -> Json {
    Json::parse(&value.to_string()).unwrap()
}

fn member<'a>(value: &'a mut Json, key: &str) -> Option<&'a mut Json> {
    value.as_obj_mut()?.get_mut(key)
}

fn elements(value: &mut Json) -> &mut [Json] {
    match value {
        Json::Arr(list) => list,
        _ => &mut [],
    }
}

/// `writeRustSchemaFixture`: the fixture's schemas as a bundled schema file (first reference names unsuffixed). Table
/// order is kept: the reference maps, and so the order of the random draws, follow it.
fn write_schema(path: &Path, mut schemas: Json) {
    let tables: Vec<String> = schemas.as_obj().unwrap().keys().cloned().collect();
    for table in tables {
        for version in elements(member(&mut schemas, &table).unwrap()) {
            for field in elements(member(version, "fields").unwrap()) {
                if let Some(Json::Str(name)) = member(field, "is_reference").and_then(|list| elements(list).first_mut()) {
                    if let Some(short) = name.strip_suffix("_tables") {
                        *name = short.to_string();
                    }
                }
            }
        }
    }
    let mut file = JsonObject::new();
    file.insert("definitions", schemas);
    let bytes = Json::Obj(file).to_json_string();
    fs::write(path, whmm_core::zstd_codec::compress(bytes.as_bytes(), 1).unwrap()).unwrap();
}

/// `createPathNormalizer`: `<GAME>` and `<TMP>` in the JSON text, whatever the slash style or letter case.
pub(crate) struct Labels(Vec<(String, &'static str)>);

impl Labels {
    pub(crate) fn new(folders: &[(&Path, &'static str)]) -> Self {
        let mut list = Vec::new();
        for (folder, label) in folders {
            let folder = text(folder);
            for variant in [folder.clone(), folder.replace('\\', "/"), folder.replace('\\', "\\\\")] {
                list.push((variant, *label));
            }
        }
        Self(list)
    }
    fn text(&self, value: &str) -> String {
        self.0.iter().fold(value.to_string(), |text, (needle, label)| replace_ignoring_case(&text, needle, label, false))
    }
    pub(crate) fn json(&self, value: &Value) -> Value {
        serde_json::from_str(&self.text(&value.to_string())).unwrap()
    }
}

pub(crate) fn snapshot(directory: &Path) -> BTreeMap<String, (u64, String)> {
    files_below(directory)
        .into_iter()
        .map(|relative| {
            let bytes = fs::read(directory.join(&relative)).unwrap();
            (relative, (bytes.len() as u64, sha256_hex(&bytes)))
        })
        .collect()
}

/// `cellValue`: what the last (strings) or first field of the TypeScript cell holds.
fn cell_value(value: &CellValue) -> Value {
    match value {
        CellValue::Boolean(v) => json!(v),
        CellValue::I16(v) => json!(v),
        CellValue::I32(v) => json!(v),
        CellValue::I64(v) => json!(v.to_string()),
        CellValue::F32(v) => json!(f64::from(*v)),
        CellValue::F64(v) => json!(v),
        CellValue::StringU8(v) => json!(v),
        CellValue::OptionalStringU8(None) => json!(0),
        CellValue::OptionalStringU8(Some(v)) => json!(v),
        CellValue::StringU16(v) => json!(String::from_utf16_lossy(v)),
    }
}

enum Decoded {
    NotATable,
    Rows(Vec<Vec<Value>>),
}

fn decode_entry(name: &str, payload: &[u8], schemas: &BTreeMap<String, Vec<DbVersion>>) -> Result<Decoded, String> {
    let lower = name.to_ascii_lowercase();
    let table = if lower.ends_with(".loc") {
        parse_loc_table(payload).map_err(|error| error.0)?
    } else if let Some((table, _)) = lower.starts_with("db\\").then(|| name[3..].split_once('\\')).flatten().filter(|(table, _)| !table.is_empty()) {
        let wanted = read_preamble(payload).map_err(|error| error.0)?.version.unwrap_or(0);
        let schema = schemas
            .get(table)
            .and_then(|versions| versions.iter().find(|version| version.version == wanted))
            .ok_or_else(|| format!("no schema version {wanted} for {table}"))?;
        parse_db_table(payload, schema).map_err(|error| error.0)?
    } else {
        return Ok(Decoded::NotATable);
    };
    Ok(Decoded::Rows(table.rows.iter().map(|row| row.iter().map(|cell| cell_value(&cell.value)).collect()).collect()))
}

/// `describePack`; with `digest_only` (real corpus) rows are only counted and hashed.
fn describe_pack(path: &Path, schemas: &BTreeMap<String, Vec<DbVersion>>, digest_only: bool) -> Value {
    let reader = match PackReader::open(&text(path), PackGame::from_id("wh3").unwrap(), u64::MAX) {
        Ok(reader) => reader,
        Err(error) => return json!({ "entries": [], "error": error.0 }),
    };
    let entries: Vec<Value> = (0..reader.index().entries.len())
        .map(|i| {
            let name = reader.index().entries[i].name.clone();
            let payload = reader.read_payload(i, u64::from(u32::MAX)).unwrap_or_else(|error| panic!("{name}: {}", error.0));
            let mut described = json!({ "name": name, "size": payload.len(), "sha256": sha256_hex(&payload) });
            match decode_entry(&name, &payload, schemas) {
                Ok(Decoded::NotATable) if !digest_only && payload.len() <= 2048 => {
                    described["text"] = json!(String::from_utf8_lossy(&payload));
                }
                Ok(Decoded::NotATable) => {}
                Ok(Decoded::Rows(mut rows)) if digest_only => {
                    described["rowCount"] = json!(rows.len());
                    described["rowsSha256"] = json!(sha256_hex(Value::from(std::mem::take(&mut rows)).to_string().as_bytes()));
                }
                Ok(Decoded::Rows(mut rows)) => {
                    rows.truncate(MAX_ROWS_PER_TABLE);
                    described["rows"] = json!(rows);
                }
                Err(error) => described["decodeError"] = json!(error),
            }
            described
        })
        .collect();
    json!({ "entries": entries })
}

/// `describeOutputFiles`: files added, changed or removed between the snapshots, with decoded packs.
pub(crate) fn describe_output_files(
    folder: &Path,
    before: &BTreeMap<String, (u64, String)>,
    after: &BTreeMap<String, (u64, String)>,
    labels: &Labels,
    schemas: &BTreeMap<String, Vec<DbVersion>>,
    digest_only: bool,
) -> Vec<Value> {
    let paths: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let mut files = Vec::new();
    for relative in paths {
        let (was, now) = (before.get(relative), after.get(relative));
        if was.zip(now).is_some_and(|(was, now)| was.1 == now.1) {
            continue;
        }
        let Some((size, hash)) = now else {
            files.push(json!({ "path": relative, "change": "removed" }));
            continue;
        };
        let mut file = json!({ "path": relative, "change": if was.is_some() { "changed" } else { "added" }, "size": size, "sha256": hash });
        let full = folder.join(relative);
        let lower = relative.to_ascii_lowercase();
        let is_pack = lower.ends_with(".pack")
            || lower.rsplit_once(".pack.withheld").is_some_and(|(_, rest)| rest.bytes().all(|b| b.is_ascii_digit()));
        if is_pack {
            file["pack"] = labels.json(&describe_pack(&full, schemas, digest_only));
        } else if !digest_only && *size <= MAX_TEXT_BYTES {
            file["text"] = json!(labels.text(&String::from_utf8_lossy(&fs::read(&full).unwrap())));
        }
        files.push(file);
    }
    files
}

/// The temp game folder of one fixture and what both request kinds take from it.
struct Fixture {
    input: Value,
    /// The same file with its key order, for what goes into a request.
    source: Json,
    temp: TempRoot,
    game: PathBuf,
    data: PathBuf,
    mods: PathBuf,
    cache: PathBuf,
}

impl Fixture {
    /// The temp folders, the schema and `graph` (the text of a `graph.json`), without any input pack.
    fn empty(graph: &str) -> Self {
        let input: Value = serde_json::from_str(graph).unwrap();
        let source = Json::parse(graph).unwrap();
        let temp = TempRoot::new("flowparity");
        let run = temp.join("run");
        let (game, cache) = (run.join("game"), temp.join("cache"));
        let (data, mods) = (game.join("data"), run.join("mods"));
        for directory in [&data, &mods, &cache] {
            fs::create_dir_all(directory).unwrap();
        }
        write_schema(&cache.join("schema.json.zst"), source.get("environment").and_then(|env| env.get("schemas")).unwrap().clone());
        Self { input, source, temp, game, data, mods, cache }
    }

    fn new(name: &str) -> Self {
        let folder = root().join(name);
        let mut graph = fs::read_to_string(folder.join("graph.json")).unwrap();
        // Off Windows `\` is an ordinary file name character (as it was for `path.join`), so the dump names that walk
        // folders are spelled with `/` to reach the same folder checks.
        if !cfg!(windows) && name == "save-dump-misc" {
            graph = graph.replace(r"..\\escaped_dump", "../escaped_dump").replace(r"sub\\folder\\nested", "sub/folder/nested");
        }
        let built = Self::empty(&graph);
        let env = &built.input["environment"];
        let copy = |from: &str, to: PathBuf| {
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::copy(folder.join(from), to).unwrap_or_else(|error| panic!("{name}: fixture file {from}: {error}"));
        };
        for pack in names(&env["modPacks"]) {
            copy(&format!("packs/{pack}"), built.mods.join(&pack));
        }
        for pack in names(&env["dataPacks"]).into_iter().chain(names(&env["dataModPacks"])) {
            copy(&format!("data/{pack}"), built.data.join(&pack));
        }
        if let Some(seeds) = env["seedFiles"].as_object() {
            for (relative, from) in seeds {
                copy(from.as_str().unwrap(), built.game.join(relative));
            }
        }
        if let Some(files) = env["gameFiles"].as_object() {
            for (relative, content) in files {
                let target = built.game.join(relative);
                fs::create_dir_all(target.parent().unwrap()).unwrap();
                fs::write(target, content.as_str().unwrap()).unwrap();
            }
        }
        if !built.data.join("manifest.txt").exists() {
            fs::write(built.data.join("manifest.txt"), names(&env["vanillaPackNames"]).join("\n")).unwrap();
        }
        built
    }

    fn run_root(&self) -> PathBuf {
        self.temp.join("run")
    }

    fn mod_path(&self, name: &str) -> String {
        let in_data = names(&self.input["environment"]["dataModPacks"]).iter().any(|pack| pack == name);
        text(&if in_data { self.data.join(name) } else { self.mods.join(name) })
    }

    fn mod_refs(&self, names: &[String]) -> Vec<Value> {
        names.iter().map(|name| json!({ "name": name, "path": self.mod_path(name) })).collect()
    }

    fn mod_names(&self, key: &str) -> Vec<String> {
        let env = &self.input["environment"];
        match env.get(key) {
            Some(list) => names(list),
            None => names(&env["modPacks"]).into_iter().chain(names(&env["dataModPacks"])).collect(),
        }
    }

    /// Everything of the request but the context and the runs. The fixtures' mods have no explicit load order, so the
    /// load order is the name order.
    fn environment(&self, enabled: &[String]) -> JsonObject {
        let env = &self.input["environment"];
        let mut order = enabled.to_vec();
        order.sort();
        let all = self.mod_refs(&self.mod_names("allMods"));
        let value = json!({
            "gamePath": text(&self.game),
            "dataFolder": text(&self.data),
            "modsFolder": text(&self.mods),
            "appData": {
                "currentGame": "wh3",
                "enabledMods": self.mod_refs(enabled),
                "allMods": all,
                "allVanillaPackNames": names(&env["vanillaPackNames"]),
                "moddersPrefix": env["moddersPrefix"].as_str().unwrap_or(""),
            },
            "schemaPath": text(&self.cache.join("schema.json.zst")),
            "userDataPath": text(&self.cache),
            "modLoadOrder": order.iter().map(|name| self.mod_path(name)).collect::<Vec<_>>(),
            "deterministic": { "nowIso": NOW_ISO, "randomSeed": RANDOM_SEED, "timeZone": "UTC" },
            "utcOffsetMinutes": 0,
        });
        let Json::Obj(object) = ordered(value) else { unreachable!() };
        object
    }

    fn all_mod_refs(&self) -> Vec<Value> {
        self.mod_refs(&self.mod_names("allMods"))
    }

    fn manual_request(&self) -> Json {
        let enabled = self.mod_names("enabledMods");
        let runs = self.input["runs"].as_array().unwrap();
        let has = |types: &[&str]| {
            runs.iter().any(|run| run["nodes"].as_array().unwrap().iter().any(|node| types.contains(&node["type"].as_str().unwrap())))
        };
        let context = self.input["context"].as_str().unwrap();
        let mut request = self.environment(&enabled);
        request.insert("context", ordered(json!(context)));
        request.insert("includeDefaultTableVersions", Json::Bool(has(&["generaterows", "generaterowsschema", "onnx"])));
        request.insert("includeDeepCloneReferences", Json::Bool(has(&["deepclone"])));
        if has(&["onnx"]) {
            request.insert("onnxRuntimePath", ordered(json!(onnx_runtime_path())));
        }
        if has(&["nativepatch", "onnx"]) {
            request.insert("nativePatchPacks", ordered(json!(self.all_mod_refs())));
        }
        let sources = self.source.get("runs").and_then(Json::as_arr).unwrap();
        let runs: Vec<Json> = runs
            .iter()
            .zip(sources)
            .enumerate()
            .map(|(index, (run, source))| {
                let mut out = JsonObject::new();
                for key in ["nodes", "connections", "nodeConfigs", "prepare"] {
                    if let Some(value) = source.get(key) {
                        out.insert(key, value.clone());
                    }
                }
                let manual = context == "manual";
                out.insert("resetCounters", Json::Bool(run["resetCounters"].as_bool().unwrap_or(manual)));
                out.insert("freshContext", Json::Bool(index == 0 || run["freshContext"] == true));
                let file_name = run["flowFileName"].as_str().unwrap_or(if manual { "manual-flow" } else { "flow" });
                out.insert("flowFileName", ordered(json!(file_name)));
                if let Some(pack) = run["flowSourcePackName"].as_str() {
                    out.insert("flowSourcePackName", ordered(json!(pack)));
                    out.insert("flowSourcePackPath", ordered(json!(self.mod_path(pack))));
                }
                Json::Obj(out)
            })
            .collect();
        request.insert("runs", Json::Arr(runs));
        Json::Obj(request)
    }

    fn launch_request(&self) -> Json {
        let launch = &self.input["launch"];
        let enabled = self.mod_names("enabledMods");
        let substitutes: serde_json::Map<String, Value> = enabled
            .iter()
            .filter_map(|name| {
                let copy = launch["overwrites"][name.as_str()].as_str()?;
                let target = copy.split('/').fold(self.game.clone(), |path, part| path.join(part));
                Some((self.mod_path(name), json!(text(&target))))
            })
            .collect();
        let mut environment = self.environment(&enabled);
        environment.insert("context", ordered(json!("launch")));
        environment.insert("includeDefaultTableVersions", Json::Bool(true));
        environment.insert("includeDeepCloneReferences", Json::Bool(true));
        environment.insert("onnxRuntimePath", ordered(json!(onnx_runtime_path())));
        environment.insert("nativePatchPacks", ordered(json!(self.all_mod_refs())));
        environment.insert("runs", Json::Arr(Vec::new()));
        let source = self.source.get("launch").unwrap();
        let mut options = ordered(json!({
            "packPathSubstitutes": substitutes,
            "cache": {
                "userDataPath": text(&self.cache),
                "appVersion": "0.0.0-parity",
                "schemaPath": text(&self.cache.join("schema.json.zst")),
                "diagnostics": true,
            },
        }));
        let user_options = source.get("userFlowOptions").cloned().unwrap_or_else(|| ordered(json!({})));
        options.as_obj_mut().unwrap().insert("userFlowOptions", user_options);
        let mut request = ordered(json!({
            "mods": self.mod_refs(&enabled),
            "testFailures": {
                "unremovable": launch.get("unremovable").cloned().unwrap_or_else(|| json!([])),
                "setAsideFails": launch.get("setAsideFails").cloned().unwrap_or_else(|| json!([])),
            },
        }));
        let object = request.as_obj_mut().unwrap();
        object.insert("environment", Json::Obj(environment));
        object.insert("launch", options);
        request
    }

    fn schemas(&self) -> BTreeMap<String, Vec<DbVersion>> {
        serde_json::from_value(self.input["environment"]["schemas"].clone()).unwrap()
    }
}

struct Ran {
    observation: Value,
    /// The raw response of the command.
    response: Value,
}

async fn call(backend: &Backend, command: &str, request: &Json) -> Result<Value, CommandError> {
    let response: Value = serde_json::from_str(&backend.call(command, &request.to_json_string(), None).await?).unwrap();
    assert_eq!(response["engine"], "rust", "{command} did not report the Rust engine");
    Ok(response)
}

pub(crate) async fn call_launch(backend: &Backend, request: Value) -> Result<Value, String> {
    call(backend, "flows_run_launch", &ordered(request)).await.map_err(|error| error.message)
}

fn backend(sink: Arc<Recorder>) -> Backend {
    Backend::with_commands("0.0.0-parity", sink, crate::commands::all_commands())
}

/// `runFlowEngine`.
async fn run_fixture(backend: &Backend, fixture: &Fixture) -> Result<Ran, String> {
    let run_root = fixture.run_root();
    let labels = Labels::new(&[(&fixture.game, "<GAME>"), (&run_root, "<TMP>")]);
    let before = snapshot(&run_root);
    let mut observation = json!({ "runs": [] });
    let response = if fixture.input.get("launch").is_some() {
        let response = call(backend, "flows_run_launch", &fixture.launch_request()).await.map_err(|error| error.message)?;
        let mut launch = labels.json(&response["launch"]);
        if let Some(cache) = launch.get_mut("cache") {
            pin_stamps(cache);
        }
        observation["launch"] = launch;
        response
    } else {
        let response = call(backend, "flows_execute_graph", &fixture.manual_request()).await.map_err(|error| error.message)?;
        let runs: Vec<Value> = response["runs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|run| {
                let mut run = run.clone();
                run.as_object_mut().unwrap().remove("opens");
                labels.json(&run)
            })
            .collect();
        observation["runs"] = Value::from(runs);
        response
    };
    let after = snapshot(&run_root);
    observation["files"] = Value::from(describe_output_files(&run_root, &before, &after, &labels, &fixture.schemas(), false));
    // The goldens were recorded on Windows.
    if !cfg!(windows) {
        observation = windows_separators(observation);
    }
    Ok(Ran { observation, response })
}

/// Off Windows: `<GAME>/a/b` and `<TMP>/a` as the Windows goldens spell them.
fn windows_separators(value: Value) -> Value {
    match value {
        Value::String(text) if text.contains("<GAME>/") || text.contains("<TMP>/") => Value::String(text.replace('/', "\\")),
        // The ONNX Runtime message carries the C++ library's own `std::stod` wording.
        Value::String(text) if text.ends_with("Status Message: stod") => Value::String(text.replace("Status Message: stod", "Status Message: invalid stod argument")),
        Value::Array(list) => Value::Array(list.into_iter().map(windows_separators).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(key, value)| (key, windows_separators(value))).collect()),
        other => other,
    }
}

fn pin_stamps(value: &mut Value) {
    match value {
        Value::Array(list) => list.iter_mut().for_each(pin_stamps),
        Value::Object(map) => {
            for (key, value) in map {
                let hash = value.as_str().is_some_and(|text| text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
                if key == "signatureHash" && hash {
                    *value = json!("<signature>");
                } else if key == "mtimeMs" && value.is_number() {
                    *value = json!("<mtime>");
                } else {
                    pin_stamps(value);
                }
            }
        }
        _ => {}
    }
}

/// `relaxEngineText`: engine-worded texts of the expected observation become prefix matchers.
fn relax_engine_text(observation: &Value, spots: &Value) -> Result<Value, String> {
    let mut copy = observation.clone();
    for spot in spots.as_array().map(Vec::as_slice).unwrap_or_default() {
        let (path, prefix) = (spot["path"].as_str().unwrap(), spot["prefix"].as_str().unwrap());
        let pointer = format!("/{path}");
        match copy.pointer_mut(&pointer) {
            Some(target) if target.as_str().is_some_and(|text| text.starts_with(prefix)) => {
                *target = json!(format!("<text-prefix:{prefix}>"));
            }
            _ => return Err(format!("engineText spot {path} does not point at a text with its prefix")),
        }
    }
    Ok(copy)
}

fn expected_observation(name: &str, input: &Value) -> Value {
    let golden = read_json(&root().join(name).join("golden.json"));
    let observation = golden.get("rustObservation").unwrap_or(&golden["observation"]);
    relax_engine_text(observation, &input["engineText"]).unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// The refusal names every node type the engine lacks and no other type of the graphs.
async fn refusal_difference(backend: &Backend, fixture: &Fixture) -> Option<String> {
    let error = match call(backend, "flows_execute_graph", &fixture.manual_request()).await {
        Ok(_) => return Some("was not refused".into()),
        Err(error) => error,
    };
    if error.code != "UNSUPPORTED_NODE_TYPES" {
        return Some(format!("refused with {}: {}", error.code, error.message));
    }
    let words: BTreeSet<&str> = error.message.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').collect();
    let runs = fixture.input["runs"].as_array().unwrap();
    runs.iter().flat_map(|run| run["nodes"].as_array().unwrap()).find_map(|node| {
        let kind = node["type"].as_str().unwrap();
        (words.contains(kind) == whmm_flows::COVERED_NODE_TYPES.contains(&kind)).then(|| format!("{kind} in: {}", error.message))
    })
}

#[tokio::test]
async fn every_flow_fixture_matches_its_frozen_golden() {
    let backend = backend(Arc::default());
    let mut failures = Vec::new();
    let mut replayed = 0;
    for name in cases() {
        let fixture = Fixture::new(&name);
        replayed += 1;
        if REFUSED.contains(&name.as_str()) {
            failures.extend(refusal_difference(&backend, &fixture).await.map(|found| format!("{name}: {found}")));
            continue;
        }
        match run_fixture(&backend, &fixture).await {
            Ok(ran) => {
                if let Some(found) = difference(&ran.observation, &expected_observation(&name, &fixture.input), true) {
                    failures.push(format!("{name}: {found}"));
                }
            }
            Err(error) => failures.push(format!("{name}: {error}")),
        }
    }
    assert_eq!(replayed, CASES);
    assert!(failures.is_empty(), "{} of {CASES} flow fixtures differ:\n{}", failures.len(), failures.join("\n"));
}

#[tokio::test]
async fn a_rust_launch_reuses_its_v17_output_and_rebuilds_a_changed_pack() {
    let backend = backend(Arc::default());
    let fixture = Fixture::new("launch-two-mods-merge");
    let mut request = fixture.launch_request();
    let cold = call(&backend, "flows_run_launch", &request).await.unwrap()["launch"].clone();
    assert_eq!(cold["cache"]["action"], "stored");
    let cache_path = fixture.cache.join("flow-execution-cache.bin");
    let before = fs::read(&cache_path).unwrap();
    let cache: Value = serde_json::from_slice(&whmm_core::zstd_codec::decompress_complete(&before).unwrap()).unwrap();
    assert_eq!(difference(&cache, &json!({ "version": 17, "byGame": { "wh3": cold["cache"]["entry"] } }), false), None);

    let warm = call(&backend, "flows_run_launch", &request).await.unwrap()["launch"].clone();
    assert_eq!(warm["cache"]["action"], "hit");
    // A shared pack can be listed twice on a cold launch. v16 and v17 store one stamp per filename.
    let cold_lines: Vec<&str> = cold["modList"].as_str().unwrap().split('\n').collect();
    let created = names(&cold["finalize"]["createdFlowPacks"]);
    let (mods, flow_packs) = cold_lines.split_at(cold_lines.len() - created.len());
    let mut expected_lines = mods.to_vec();
    for (index, line) in flow_packs.iter().enumerate() {
        if !flow_packs[..index].contains(line) {
            expected_lines.push(line);
        }
    }
    assert_eq!(warm["modList"].as_str().unwrap().split('\n').collect::<Vec<_>>(), expected_lines);
    assert_eq!(warm["perMod"], json!([]));
    assert_eq!(fs::read(&cache_path).unwrap(), before);

    let output = PathBuf::from(&created[0]);
    let original = fs::read(&output).unwrap();
    let mut changed = original.clone();
    changed.extend_from_slice(b"external change");
    fs::write(&output, changed).unwrap();
    let rebuilt = call(&backend, "flows_run_launch", &request).await.unwrap()["launch"].clone();
    assert_eq!(rebuilt["cache"]["action"], "stored");
    assert_eq!(fs::read(&output).unwrap(), original);

    let cache_args = member(member(&mut request, "launch").unwrap(), "cache").unwrap();
    cache_args.as_obj_mut().unwrap().insert("schemaPath", ordered(json!(text(&fixture.cache.join("missing.json")))));
    let missing = call(&backend, "flows_run_launch", &request).await.unwrap()["launch"].clone();
    assert!(missing.get("cache").is_none(), "{missing}");
    assert_eq!(missing["modList"], cold["modList"]);
}

#[tokio::test]
async fn a_rust_launch_emits_processing_and_mod_progress() {
    let sink = Arc::new(Recorder::default());
    let backend = backend(sink.clone());
    let fixture = Fixture::new("launch-two-mods-merge");
    let ran = run_fixture(&backend, &fixture).await.unwrap();
    let mods = names(&ran.observation["launch"]["modsWithFlows"]);
    assert!(!mods.is_empty());
    let total = mods.len();
    let event = |mod_name: Value, message: Value, completed: usize| {
        json!({ "requestId": null, "modName": mod_name, "message": message, "completed": completed, "total": total })
    };
    let mut expected = vec![event(Value::Null, json!("Processing flows..."), 0)];
    expected.extend(mods.iter().enumerate().map(|(index, name)| event(json!(name), Value::Null, index)));
    expected.push(event(Value::Null, Value::Null, total));
    let events: Vec<Value> = sink
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(name, _)| name == "flows_launch_progress")
        .map(|(_, payload)| serde_json::from_str(payload).unwrap())
        .collect();
    assert_eq!(events, expected);
}

#[tokio::test]
async fn a_manual_rust_run_returns_the_saved_files_it_would_open() {
    let backend = backend(Arc::default());
    let fixture = Fixture::new("save-options-and-defaults");
    let ran = run_fixture(&backend, &fixture).await.unwrap();
    let labels = Labels::new(&[(&fixture.game, "<GAME>"), (&fixture.run_root(), "<TMP>")]);
    let opens: Vec<Value> = ran.response["runs"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|run| run["opens"].as_array().cloned().unwrap_or_default())
        .map(|open| labels.json(&open))
        .collect();
    let path = if cfg!(windows) { "<GAME>\\whmm_flows\\opened_out.pack" } else { "<GAME>/whmm_flows/opened_out.pack" };
    // Only the save that asks to open its file; a launch never opens (the unit test in whmm-flows).
    assert_eq!(opens, vec![json!({ "path": path, "inViewer": true, "inWindows": true })]);
}

/// The coverage checks of the fixture set itself.
#[test]
fn the_fixtures_cover_every_node_type_and_executor_rule() {
    let mut executed = BTreeSet::new();
    let mut rules = BTreeSet::new();
    let mut spots = 0;
    for name in cases() {
        let input = read_json(&root().join(&name).join("graph.json"));
        let golden = read_json(&root().join(&name).join("golden.json"));
        let runs = input["runs"].as_array().unwrap();
        let types_of = |run: &Value| -> BTreeMap<String, String> {
            run["nodes"].as_array().unwrap().iter().map(|node| (node["id"].as_str().unwrap().into(), node["type"].as_str().unwrap().into())).collect()
        };
        for (index, result) in golden["observation"]["runs"].as_array().unwrap().iter().enumerate() {
            let types = types_of(&runs[index]);
            executed.extend(result["nodes"].as_object().unwrap().keys().map(|id| types[id].clone()));
        }
        let used: BTreeSet<String> = runs.iter().flat_map(|run| types_of(run).into_values()).collect();
        for declared in names(&input["coverage"]["nodes"]) {
            assert!(used.contains(&declared), "{name} declares coverage of {declared}, which its graphs do not contain");
        }
        rules.extend(names(&input["coverage"]["rules"]));
        if let Some(list) = input["engineText"].as_array() {
            spots += list.len();
            relax_engine_text(&golden["observation"], &input["engineText"]).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
        assert_eq!(input.get("rustExpected").is_some(), golden.get("rustObservation").is_some(), "{name}");
    }
    let missing: Vec<&&str> = whmm_flows::COVERED_NODE_TYPES.iter().filter(|kind| !executed.contains(**kind)).collect();
    assert!(missing.is_empty(), "no frozen observation for {missing:?}");
    let expected = (1..=17).map(|n| format!("E{n}")).chain([1, 4, 5, 6, 7, 8, 9].map(|n| format!("L{n}")));
    let uncovered: Vec<String> = expected.filter(|rule| !rules.contains(rule)).collect();
    assert!(uncovered.is_empty(), "uncovered rules {uncovered:?}");
    assert_eq!(spots, 22);
}

#[test]
fn the_parity_comparison_matches_any_and_engine_texts() {
    let ok = |actual: Value, expected: Value| difference(&actual, &expected, true).is_none();
    assert!(ok(json!({"a": 1, "b": ["x", {"c": 2}]}), json!({"a": 1, "b": ["x", {"c": 2}]})));
    assert!(ok(json!({"a": 1, "e": "text"}), json!({"a": 1, "e": "<any>"})));
    assert!(!ok(json!({"a": 1}), json!({"a": 1, "e": "<any>"})));
    assert!(!ok(json!({"a": 1, "b": [1, 2]}), json!({"a": 1, "b": [1]})));
    assert!(!ok(json!({"a": 2}), json!({"a": 1})));
    assert!(!ok(json!({}), json!({"a": null})));

    let observation = json!({"runs": [{"nodes": {"a": {"success": false, "error": "Invalid regular expression: /[/"}}}]});
    let spots = json!([{"path": "runs/0/nodes/a/error", "prefix": "Invalid regular"}]);
    let relaxed = relax_engine_text(&observation, &spots).unwrap();
    let actual = |error: &str| json!({"runs": [{"nodes": {"a": {"success": false, "error": error}}}]});
    assert!(ok(actual("Invalid regular expression: other wording"), relaxed.clone()));
    assert!(!ok(actual("Something else"), relaxed));
    let any_text = relax_engine_text(&observation, &json!([{"path": "runs/0/nodes/a/error", "prefix": ""}])).unwrap();
    assert!(ok(actual("whatever"), any_text.clone()));
    assert!(!ok(actual(""), any_text));
    assert!(relax_engine_text(&observation, &json!([{"path": "runs/0/nodes/a/success", "prefix": ""}])).is_err());
}

// --- bounds that need inputs too large to keep as fixtures ----------------------------------------------------------

/// A PFH5 pack as the app writes raw packs (`packBytes` of the case builder).
fn write_pack(path: &Path, entries: Vec<(&str, Vec<u8>)>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let entries: Vec<PackWriteEntry> = entries.into_iter().map(|(name, bytes)| PackWriteEntry::buffer(name, bytes, false)).collect();
    let metadata = PackWriteMetadata {
        game: PackGame::from_id("wh3").unwrap(),
        byte_mask: 3,
        ref_file_count: 0,
        header_buffer: [255, 255, 255, 127],
        dependencies: Vec::new(),
        dependency_bytes: None,
        trailing_bytes: None,
        pack_type: None,
    };
    write_raw_pack(&text(path), &entries, &metadata).unwrap();
}

fn graph_node(id: &str, kind: &str, data: Value) -> Value {
    let mut fields = json!({ "label": id, "type": kind });
    fields.as_object_mut().unwrap().extend(data.as_object().unwrap().clone());
    json!({ "id": id, "type": kind, "position": { "x": 0, "y": 0 }, "data": fields })
}

fn graph_edge(source: &str, target: &str) -> Value {
    json!({ "id": format!("{source}:->{target}:"), "sourceId": source, "targetId": target })
}

/// The 160 MiB bound on a contribution Save Changes keeps from an earlier output pack.
#[tokio::test]
async fn save_changes_keeps_a_contribution_at_160_mib_and_refuses_one_above() {
    const NAME: &str = "whmm_patch_contributions/v1/big.wh3patchcontrib.json";
    const LIMIT: usize = 160 * 1024 * 1024;
    // The standard schemas and base mod of the fixtures.
    let base = root().join("add-column-extras");
    let schemas = read_json(&base.join("graph.json"))["environment"]["schemas"].clone();
    let graph = json!({
        "context": "launch",
        "environment": { "modPacks": ["units_mod.pack"], "schemas": schemas },
        "runs": [{
            "nodes": [
                graph_node("packs", "packedfiles", json!({ "textValue": "units_mod.pack" })),
                graph_node("land", "tableselectiondropdown", json!({ "selectedTable": "land_units_tables" })),
                graph_node("save", "savechanges", json!({ "packName": "out", "flowExecutionId": "parity", "openInWindows": false })),
            ],
            "connections": [graph_edge("packs", "land"), graph_edge("land", "save")],
        }],
    });
    let backend = backend(Arc::default());
    for (size, refused) in [(LIMIT + 1, true), (LIMIT, false)] {
        let fixture = Fixture::empty(&graph.to_string());
        fs::copy(base.join("packs/base_mod.pack"), fixture.mods.join("units_mod.pack")).unwrap();
        write_pack(&fixture.game.join("whmm_flows").join("out.pack"), vec![(NAME, vec![0; size])]);
        let response = call(&backend, "flows_execute_graph", &fixture.manual_request()).await.unwrap();
        let save = &response["runs"][0]["nodes"]["save"];
        if refused {
            let message = format!("Failed to save pack file: uncompressed payload {NAME} exceeds the {LIMIT}-byte limit");
            assert_eq!(save["error"], json!(message), "{save}");
        } else {
            assert_eq!(save["success"], true, "{save}");
        }
    }
}

/// The 512 MB cap of Pack File Operations.
#[tokio::test]
async fn pack_file_operations_refuses_a_copy_above_512_mb() {
    const REFUSAL: &str = "Copying big_mod.pack would carry 513MB into the output pack, above the 512MB limit. Point this node at the pack you are changing rather than at every enabled mod.";
    let copy = json!({ "fileOperations": [{ "id": "c1", "operation": "copy", "targetMatch": "name", "target": "small.txt", "destination": "c\\{name}" }] });
    let graph = json!({
        "context": "manual",
        "environment": { "modPacks": ["big_mod.pack", "small_mod.pack"], "enabledMods": ["big_mod.pack", "small_mod.pack"], "schemas": {} },
        "runs": [{
            "nodes": [
                graph_node("big", "packedfiles", json!({ "textValue": "big_mod.pack" })),
                graph_node("small", "packedfiles", json!({ "textValue": "small_mod.pack" })),
                graph_node("cap", "packfileoperations", copy.clone()),
                graph_node("ok", "packfileoperations", copy),
            ],
            "connections": [graph_edge("big", "cap"), graph_edge("small", "ok")],
        }],
    });
    let fixture = Fixture::empty(&graph.to_string());
    // 512 MB + 512 KB of payload: Math.round(512.5) is 513.
    let big = vec![0; 512 * 1024 * 1024 + 512 * 1024];
    write_pack(&fixture.mods.join("big_mod.pack"), vec![("big.bin", big), ("small.txt", b"small".to_vec())]);
    write_pack(&fixture.mods.join("small_mod.pack"), vec![("small.txt", b"small".to_vec())]);
    let response = call(&backend(Arc::default()), "flows_execute_graph", &fixture.manual_request()).await.unwrap();
    let nodes = &response["runs"][0]["nodes"];
    assert_eq!(nodes["cap"]["success"], false, "{nodes}");
    assert_eq!(nodes["cap"]["error"], REFUSAL);
    assert_eq!(nodes["ok"]["success"], true, "{nodes}");
}
